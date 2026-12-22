use std::collections::{BTreeMap, HashSet};
use std::ffi::OsString;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, fcntl};
use nix::sys::signal::{SigSet, Signal, kill, killpg};
use nix::sys::wait::{Id, WaitPidFlag, WaitStatus, waitid, waitpid};
use nix::unistd::Pid;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;
use shell_core::value::{Code, StructuredDiagnostic};

use crate::cgroup::{Cgroups, Group};
use crate::handoff::MAX_OUTSTANDING;
use crate::limits;
use crate::link::{self, Order};
use crate::protocol::{CeilingText, answer_line, diag, io_err, not_found};
use crate::socket;
use crate::supervisor;

mod connection;

const MAX_CONNECTIONS: usize = 64;
const MAX_TOKEN_SKIPS: usize = 8;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
const CHANNEL_BUFFER: usize = 64 * 1024;
const EXIT_GRACE: Duration = Duration::from_millis(500);
const CLOSE_GRACE: Duration = Duration::from_secs(5);
const LEAVE_GRACE: Duration = Duration::from_secs(5);
const DESCRIPTOR_TABLE: i32 = 4096;
pub(crate) const MAX_CONTROL_REPLY: usize = 64 * 1024;
const LINE_START: u64 = 64 * 1024;
const MID_LINE: Duration = Duration::from_secs(30);
const MAX_ROGUE_LINES: usize = 16;
const DEFAULT_MAX_SESSIONS: usize = 256;
const MAX_TOMBSTONES: usize = 65_536;
const SUPERVISOR_WAIT: Duration = Duration::from_secs(5);
const SUPERVISOR_MARGIN: Duration = Duration::from_millis(500);
const SUPERVISOR_STOP_GRACE: Duration = Duration::from_secs(2);

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const SIGABRT: i32 = 6;

fn describe(
    status: std::io::Result<ExitStatus>,
    memory_mb: u64,
    at_limit: bool,
    self_cap: bool,
) -> String {
    match status {
        Ok(status) => match (status.signal(), status.code()) {
            (Some(signal), _) if at_limit => {
                format!("was killed by signal {signal} at its {memory_mb} MiB memory limit")
            }
            (Some(SIGABRT), _) if self_cap => format!(
                "aborted (signal {SIGABRT}); under its {memory_mb} MiB rlimit cap that is how a failed allocation ends a worker"
            ),
            (Some(signal), _) => format!("was killed by signal {signal}"),
            (None, Some(code)) => format!("exited with status {code}"),
            (None, None) => "ended".to_string(),
        },
        Err(e) => format!("could not be waited for: {e}"),
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Session(String),
    Helper,
}

impl Role {
    fn session_id(&self) -> Option<&str> {
        match self {
            Self::Session(sid) => Some(sid.as_str()),
            Self::Helper => None,
        }
    }

    fn label(&self) -> &str {
        match self {
            Self::Session(sid) => sid.as_str(),
            Self::Helper => "helper",
        }
    }
}

fn lost(role: &Role, how: Option<String>) -> StructuredDiagnostic {
    let how = how.unwrap_or_else(|| "closed its connection".to_string());
    let message = match role {
        Role::Session(sid) => format!("the worker of session `{sid}` {how} before it answered"),
        Role::Helper => format!("the helper worker {how} before it answered"),
    };
    diag(Code::SessionLost, message)
}

fn tombstones_full(cap: usize) -> StructuredDiagnostic {
    diag(
        Code::SessionLimit,
        format!(
            "the ceiling tombstone table is full ({cap} entries); cannot record a new restricted session"
        ),
    )
}

fn tombstone(ended: &mut BTreeMap<String, CeilingText>, worker: &Worker) {
    if let (Role::Session(sid), Some(ceiling)) = (&worker.role, worker.ceiling.get()) {
        ended.insert(sid.clone(), ceiling.clone());
    }
}

enum Verdict {
    Succeeded,
    Failed,
    Unreadable,
}

fn verdict(line: &[u8]) -> Verdict {
    #[derive(Deserialize)]
    struct Reply {
        error: Option<IgnoredAny>,
        result: Option<IgnoredAny>,
    }
    match serde_json::from_slice::<Reply>(line) {
        Ok(Reply { error: Some(_), .. }) => Verdict::Failed,
        Ok(Reply {
            result: Some(_), ..
        }) => Verdict::Succeeded,
        _ => Verdict::Unreadable,
    }
}

fn read_capped(reader: &mut impl BufRead, cap: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader.take(cap as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() > cap {
        return Err(std::io::Error::other("line over the limit"));
    }
    Ok(Some(line))
}

#[derive(Default)]
struct Exit {
    dead: AtomicBool,
    how: Mutex<Option<String>>,
    ended: Condvar,
}

impl Exit {
    fn mark_dead(&self) {
        self.dead.store(true, Ordering::SeqCst);
    }

    fn finish(&self, how: String) {
        *lock(&self.how) = Some(how);
        self.ended.notify_all();
    }

    fn gone(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    fn describe(&self, grace: Duration) -> Option<String> {
        let held = lock(&self.how);
        let (held, _) = self
            .ended
            .wait_timeout_while(held, grace, |how| how.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        held.clone()
    }
}

#[derive(Default)]
struct Watch {
    exited: bool,
    dismissed: bool,
}

struct Worker {
    role: Role,
    parent: Option<String>,
    ceiling: OnceLock<CeilingText>,
    granted: limits::Granted,
    line_cap: usize,
    orders: Mutex<UnixStream>,
    replies: Mutex<BufReader<UnixStream>>,
    overran: AtomicBool,
    stalled: AtomicBool,
    mid_line: Duration,
    gate: Mutex<Option<File>>,
    pid: Mutex<Option<Pid>>,
    group: Mutex<Option<PathBuf>>,
    watch: Mutex<Watch>,
    watch_wake: Condvar,
    forks: AtomicUsize,
    rogue: AtomicUsize,
    exit: Exit,
}

impl Worker {
    fn admit_fork(self: &Arc<Self>) -> Option<ForkTicket> {
        if self.forks.fetch_add(1, Ordering::SeqCst) >= MAX_OUTSTANDING {
            self.forks.fetch_sub(1, Ordering::SeqCst);
            return None;
        }
        Some(ForkTicket(Arc::clone(self)))
    }

    fn why(&self) -> Option<String> {
        if self.overran.load(Ordering::SeqCst) {
            return Some(format!(
                "sent a line over the monitor's {} byte limit and was ended",
                self.line_cap
            ));
        }
        if self.stalled.load(Ordering::SeqCst) {
            return Some(format!(
                "stopped in the middle of a line for {} s and was ended",
                self.mid_line.as_secs_f32()
            ));
        }
        self.exit.describe(EXIT_GRACE)
    }

    fn stall(&self) {
        self.stalled.store(true, Ordering::SeqCst);
        self.dismiss();
        self.terminate();
    }

    fn overrun(&self) {
        self.overran.store(true, Ordering::SeqCst);
        self.dismiss();
        self.terminate();
    }

    fn terminate(&self) {
        if self.exit.gone() {
            return;
        }
        if let Some(pid) = *lock(&self.pid) {
            let _ = kill(pid, Signal::SIGKILL);
        }
        if let Some(dir) = lock(&self.group).as_deref() {
            kill_group(dir);
        }
    }

    fn rogue_line(&self) -> bool {
        let seen = self.rogue.fetch_add(1, Ordering::Relaxed) + 1;
        if seen == 1 {
            eprintln!(
                "koa: session `{}`: dropped an unsolicited worker line",
                self.role.label()
            );
        }
        if seen >= MAX_ROGUE_LINES {
            self.dismiss();
            self.terminate();
            return true;
        }
        false
    }

    fn ask(
        &self,
        order: &Order,
        descriptor: Option<BorrowedFd<'_>>,
    ) -> Result<String, StructuredDiagnostic> {
        let mut replies = lock(&self.replies);
        link::send(&lock(&self.orders), order, descriptor)
            .map_err(|_| lost(&self.role, self.why()))?;
        match read_capped(&mut *replies, self.line_cap) {
            Ok(Some(line)) => String::from_utf8(line).map_err(|_| lost(&self.role, None)),
            Ok(None) => Err(lost(&self.role, self.why())),
            Err(_) => {
                self.overrun();
                Err(lost(&self.role, self.why()))
            }
        }
    }

    fn hand_over(&self, stream: &UnixStream) -> Result<(), StructuredDiagnostic> {
        link::send(&lock(&self.orders), &Order::Channel, Some(stream.as_fd()))
            .map_err(|_| lost(&self.role, self.why()))
    }

    fn tell(
        &self,
        order: &Order,
        descriptor: Option<BorrowedFd<'_>>,
    ) -> Result<(), StructuredDiagnostic> {
        link::send(&lock(&self.orders), order, descriptor).map_err(|_| lost(&self.role, self.why()))
    }

    fn dismiss(&self) {
        let _ = lock(&self.orders).shutdown(Shutdown::Both);
        self.pulse();
        let mut watch = lock(&self.watch);
        watch.dismissed = true;
        self.watch_wake.notify_all();
    }

    fn pulse(&self) {
        if let Some(gate) = lock(&self.gate).as_mut() {
            let _ = gate.write_all(&[supervisor::KILL]);
        }
    }
}

enum Entry {
    Starting,
    Live(Arc<Worker>),
}

#[derive(Default)]
struct Table {
    live: BTreeMap<String, Entry>,
    ended: BTreeMap<String, CeilingText>,
}

struct Shared {
    limits: limits::Server,
    line_cap: usize,
    mid_line_ms: AtomicU64,
    close_grace_ms: AtomicU64,
    max_sessions: AtomicUsize,
    max_tombstones: usize,
    abi_max: Mutex<Option<OsString>>,
    stop_sweep: Arc<(Mutex<bool>, Condvar)>,
    cgroups: Option<Cgroups>,
    next_group: AtomicU64,
    next_token: AtomicU64,
    table: Mutex<Table>,
    settled: Condvar,
    next_id: AtomicU64,
    helper: Mutex<Option<Arc<Worker>>>,
}

fn isolated_under(table: &BTreeMap<String, Entry>, root: &str) -> Vec<Arc<Worker>> {
    let mut found = Vec::new();
    let mut seen = HashSet::from([root.to_string()]);
    let mut parents = vec![root.to_string()];
    while let Some(parent) = parents.pop() {
        for (sid, entry) in table {
            if let Entry::Live(child) = entry
                && child.parent.as_deref() == Some(parent.as_str())
                && seen.insert(sid.clone())
            {
                found.push(Arc::clone(child));
                parents.push(sid.clone());
            }
        }
    }
    found
}

#[derive(Clone)]
struct Monitor(Arc<Shared>);

impl Monitor {
    fn start() -> Result<Self, StructuredDiagnostic> {
        if let Ok(fd) = fcntl(0, FcntlArg::F_DUPFD_CLOEXEC(DESCRIPTOR_TABLE)) {
            let _ = nix::unistd::close(fd);
        }
        let limits = limits::Server::from_environment()?;
        let max_sessions = limits::max_sessions()?;
        let sweep_interval = limits::sweep_interval()?;
        let abi_max = std::env::var_os("KOA_LANDLOCK_ABI_MAX");
        let wanted = limits::cgroups_wanted()?;
        eprintln!(
            "koa: session limits: {} MiB of memory per session, {}",
            limits.memory_mb,
            limits.memory_source.describe()
        );
        let cgroups = if wanted {
            match Cgroups::detect() {
                Ok(cgroups) => {
                    eprintln!(
                        "koa: session limits: cgroup group base {}",
                        cgroups.base().display()
                    );
                    Some(cgroups)
                }
                Err(why) => {
                    eprintln!(
                        "koa: session limits: cgroups unavailable: {why}; workers use rlimits only"
                    );
                    None
                }
            }
        } else {
            eprintln!("koa: session limits: cgroups turned off; workers use rlimits only");
            None
        };
        let monitor = Self::with_server(limits, MAX_CONTROL_REPLY, cgroups);
        monitor
            .0
            .max_sessions
            .store(max_sessions, Ordering::Relaxed);
        *lock(&monitor.0.abi_max) = abi_max;
        if let Err(e) = monitor.helper() {
            if monitor.0.cgroups.is_some() {
                eprintln!(
                    "koa: the helper worker could not start under the cgroup; KOA_SESSION_CGROUPS=off runs without cgroups"
                );
            }
            return Err(e);
        }
        start_sweeper(sweep_interval, Arc::clone(&monitor.0.stop_sweep));
        Ok(monitor)
    }

    fn kill_sessions(&self) {
        let table = lock(&self.0.table);
        for entry in table.live.values() {
            if let Entry::Live(worker) = entry {
                worker.dismiss();
            }
        }
    }

    fn leave(&self) {
        {
            *lock(&self.0.stop_sweep.0) = true;
            self.0.stop_sweep.1.notify_all();
        }
        self.kill_sessions();
        let helper = lock(&self.0.helper).as_ref().map(Arc::clone);
        if let Some(helper) = helper {
            helper.dismiss();
            let _ = helper.exit.describe(LEAVE_GRACE);
        }
    }

    fn with_server(limits: limits::Server, line_cap: usize, cgroups: Option<Cgroups>) -> Self {
        Self::with_caps(limits, line_cap, cgroups, MAX_TOMBSTONES)
    }

    fn with_caps(
        limits: limits::Server,
        line_cap: usize,
        cgroups: Option<Cgroups>,
        max_tombstones: usize,
    ) -> Self {
        Self(Arc::new(Shared {
            limits,
            line_cap,
            mid_line_ms: AtomicU64::new(MID_LINE.as_millis() as u64),
            close_grace_ms: AtomicU64::new(CLOSE_GRACE.as_millis() as u64),
            max_sessions: AtomicUsize::new(DEFAULT_MAX_SESSIONS),
            max_tombstones,
            abi_max: Mutex::new(None),
            stop_sweep: Arc::new((Mutex::new(false), Condvar::new())),
            cgroups,
            next_group: AtomicU64::new(1),
            next_token: AtomicU64::new(1),
            table: Mutex::new(Table::default()),
            settled: Condvar::new(),
            next_id: AtomicU64::new(1),
            helper: Mutex::new(None),
        }))
    }

    fn helper(&self) -> Result<Arc<Worker>, StructuredDiagnostic> {
        let mut slot = lock(&self.0.helper);
        if let Some(worker) = slot.as_ref().filter(|worker| !worker.exit.gone()) {
            return Ok(Arc::clone(worker));
        }
        let defaults = self.0.limits.defaults();
        let worker = self
            .spawn(Role::Helper, None, defaults)
            .map_err(spawn_failure)?;
        let started = worker.ask(&Order::ConfineHelper, None)?;
        if !matches!(verdict(started.as_bytes()), Verdict::Succeeded) {
            worker.dismiss();
            return Err(diag(
                Code::RpcThread,
                "the helper worker could not confine itself",
            ));
        }
        *slot = Some(Arc::clone(&worker));
        Ok(worker)
    }

    fn worker(
        &self,
        role: Role,
        parent: Option<String>,
        granted: limits::Granted,
    ) -> std::io::Result<(Arc<Worker>, UnixStream)> {
        let (mine, theirs) = UnixStream::pair()?;
        let worker = Arc::new(Worker {
            role,
            parent,
            ceiling: OnceLock::new(),
            granted,
            line_cap: self.0.line_cap,
            replies: Mutex::new(BufReader::new(mine.try_clone()?)),
            orders: Mutex::new(mine),
            overran: AtomicBool::new(false),
            stalled: AtomicBool::new(false),
            mid_line: Duration::from_millis(self.0.mid_line_ms.load(Ordering::Relaxed)),
            gate: Mutex::new(None),
            pid: Mutex::new(None),
            group: Mutex::new(None),
            watch: Mutex::new(Watch::default()),
            watch_wake: Condvar::new(),
            forks: AtomicUsize::new(0),
            rogue: AtomicUsize::new(0),
            exit: Exit::default(),
        });
        Ok((worker, theirs))
    }

    fn spawn(
        &self,
        role: Role,
        parent: Option<String>,
        granted: limits::Granted,
    ) -> std::io::Result<Arc<Worker>> {
        let (worker, theirs) = self.worker(role.clone(), parent, granted)?;
        let self_cap = self.0.cgroups.is_none().then_some(granted.memory_mb);
        let (handoff, arrival) = mpsc::channel::<(i32, Option<Group>)>();
        let watcher = Arc::clone(&worker);
        let monitor = self.clone();
        thread::Builder::new().spawn(move || {
            if let Ok((pid, group)) = arrival.recv() {
                let status = await_supervisor(Pid::from_raw(pid), &watcher);
                watcher.exit.mark_dead();
                let at_limit = group.as_ref().is_some_and(Group::hit_memory_limit);
                let how = describe(status, granted.memory_mb, at_limit, self_cap.is_some());
                if let Some(group) = &group {
                    *lock(&watcher.group) = None;
                    group.kill_and_remove();
                }
                monitor.retire(&watcher);
                watcher.exit.finish(how);
            }
        })?;
        let abi_max = lock(&self.0.abi_max).clone();
        let (pid, mut gate) = start_process(theirs, self_cap, abi_max.as_ref())?;
        *lock(&worker.pid) = Some(Pid::from_raw(pid));
        let group = match self.0.cgroups.as_ref() {
            None => None,
            Some(cgroups) => match self.group_for(cgroups, &role, pid, granted.memory_mb) {
                Ok((group, dir)) => {
                    *lock(&worker.group) = Some(dir);
                    Some(group)
                }
                Err(e) => {
                    eprintln!(
                        "koa: session `{}`: cgroup under {} refused: {e}",
                        role.label(),
                        cgroups.base().display()
                    );
                    let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
                    let _ = handoff.send((pid, None));
                    return Err(std::io::Error::other(format!(
                        "the session's cgroup could not be set up: {e}"
                    )));
                }
            },
        };
        let escalator = Arc::clone(&worker);
        if thread::Builder::new()
            .spawn(move || escalate(escalator, Pid::from_raw(pid)))
            .is_err()
        {
            let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
            if let Some(group) = &group {
                group.kill_and_remove();
            }
            let _ = handoff.send((pid, None));
            return Err(std::io::Error::other(
                "the supervisor cannot be watched; a stopped supervisor would hold the session",
            ));
        }
        let _ = gate.write_all(&[supervisor::GO]);
        *lock(&worker.gate) = Some(gate);
        let _ = handoff.send((pid, group));
        Ok(worker)
    }

    fn group_for(
        &self,
        cgroups: &Cgroups,
        role: &Role,
        pid: i32,
        memory_mb: u64,
    ) -> std::io::Result<(Group, PathBuf)> {
        let name = group_name(role, self.0.next_group.fetch_add(1, Ordering::Relaxed));
        let group = cgroups.create(&name, memory_mb)?;
        if let Err(e) = group.admit(pid as u32) {
            group.kill_and_remove();
            return Err(e);
        }
        Ok((group, cgroups.base().join(name)))
    }

    fn retire(&self, worker: &Arc<Worker>) {
        let Some(sid) = worker.role.session_id() else {
            return;
        };
        let orphans = {
            let mut table = lock(&self.0.table);
            let mine = matches!(
                table.live.get(sid),
                Some(Entry::Live(held)) if Arc::ptr_eq(held, worker)
            );
            let mut orphans = Vec::new();
            if mine {
                table.live.remove(sid);
                tombstone(&mut table.ended, worker);
                orphans = isolated_under(&table.live, sid);
            }
            self.0.settled.notify_all();
            orphans
        };
        for child in orphans {
            let _ = child.tell(&Order::Orphaned, None);
        }
    }

    fn release(&self, worker: &Arc<Worker>) -> Option<Vec<Arc<Worker>>> {
        let sid = worker.role.session_id()?;
        let mut table = lock(&self.0.table);
        let held = matches!(
            table.live.get(sid),
            Some(Entry::Live(held)) if Arc::ptr_eq(held, worker)
        );
        if !held {
            return None;
        }
        table.live.remove(sid);
        tombstone(&mut table.ended, worker);
        let mut released = vec![Arc::clone(worker)];
        released.extend(isolated_under(&table.live, sid));
        for gone in &released[1..] {
            if let Some(child_sid) = gone.role.session_id() {
                table.live.remove(child_sid);
            }
            tombstone(&mut table.ended, gone);
        }
        self.0.settled.notify_all();
        Some(released)
    }

    fn lookup(&self, sid: &str) -> Option<Arc<Worker>> {
        let mut table = lock(&self.0.table);
        loop {
            match table.live.get(sid) {
                Some(Entry::Live(worker)) => return Some(Arc::clone(worker)),
                Some(Entry::Starting) => {
                    table = self
                        .0
                        .settled
                        .wait(table)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                None => return None,
            }
        }
    }

    fn full(&self, table: &Table) -> Option<StructuredDiagnostic> {
        let cap = self.0.max_sessions.load(Ordering::Relaxed);
        (table.live.len() >= cap).then(|| {
            diag(
                Code::SessionLimit,
                format!(
                    "{cap} sessions are already live, the limit set by {}",
                    limits::SESSIONS_NAME
                ),
            )
        })
    }

    fn claim(&self, sid: &str) -> Result<(bool, Option<CeilingText>), StructuredDiagnostic> {
        let mut table = lock(&self.0.table);
        loop {
            match table.live.get(sid) {
                None => {
                    if let Some(refusal) = self.full(&table) {
                        return Err(refusal);
                    }
                    let floor = table.ended.get(sid).cloned();
                    table.live.insert(sid.to_string(), Entry::Starting);
                    return Ok((true, floor));
                }
                Some(Entry::Live(_)) => return Ok((false, None)),
                Some(Entry::Starting) => {
                    table = self
                        .0
                        .settled
                        .wait(table)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    fn token(&self) -> String {
        format!("copy-{}", self.0.next_token.fetch_add(1, Ordering::Relaxed))
    }

    fn allocate(&self) -> Result<String, StructuredDiagnostic> {
        let mut table = lock(&self.0.table);
        if let Some(refusal) = self.full(&table) {
            return Err(refusal);
        }
        loop {
            let sid = format!("sess-{}", self.0.next_id.fetch_add(1, Ordering::Relaxed));
            if !table.live.contains_key(&sid) && !table.ended.contains_key(&sid) {
                table.live.insert(sid.clone(), Entry::Starting);
                return Ok(sid);
            }
        }
    }

    fn settle(&self, sid: &str, worker: Option<&Arc<Worker>>) -> Result<(), StructuredDiagnostic> {
        let mut table = lock(&self.0.table);
        let outcome = match worker {
            None => {
                table.live.remove(sid);
                Ok(())
            }
            Some(worker) if worker.exit.gone() => {
                table.live.remove(sid);
                tombstone(&mut table.ended, worker);
                Err(lost(&Role::Session(sid.to_string()), worker.why()))
            }
            Some(worker)
                if worker.parent.as_deref().is_some_and(|parent| {
                    !matches!(table.live.get(parent), Some(Entry::Live(_)))
                }) =>
            {
                let parent = worker.parent.as_deref().unwrap_or_default();
                table.live.remove(sid);
                Err(not_found(parent))
            }
            Some(worker)
                if worker.ceiling.get().is_some()
                    && !table.ended.contains_key(sid)
                    && table.ended.len() >= self.0.max_tombstones =>
            {
                table.live.remove(sid);
                Err(tombstones_full(self.0.max_tombstones))
            }
            Some(worker) => {
                table
                    .live
                    .insert(sid.to_string(), Entry::Live(Arc::clone(worker)));
                Ok(())
            }
        };
        self.0.settled.notify_all();
        outcome
    }

    fn start_worker(
        &self,
        sid: String,
        parent: Option<String>,
        granted: limits::Granted,
        order: &Order,
        descriptor: Option<BorrowedFd<'_>>,
        id: Option<&Value>,
    ) -> Result<(Arc<Worker>, String), Vec<u8>> {
        let refuse = |error: StructuredDiagnostic| {
            let _ = self.settle(&sid, None);
            answer_line(id, Err(error))
        };
        let worker = self
            .spawn(Role::Session(sid.clone()), parent, granted)
            .map_err(|e| refuse(spawn_failure(e)))?;
        let line = worker.ask(order, descriptor).map_err(|e| {
            worker.dismiss();
            refuse(e)
        })?;
        match verdict(line.as_bytes()) {
            Verdict::Succeeded => {}
            Verdict::Failed => {
                worker.dismiss();
                let _ = self.settle(&sid, None);
                return Err(line.into_bytes());
            }
            Verdict::Unreadable => {
                worker.dismiss();
                return Err(refuse(lost(
                    &Role::Session(sid.clone()),
                    Some("sent an unreadable reply".to_string()),
                )));
            }
        }
        let (reply, reply_ceiling) = self.take_ceiling_and_with_limits(line, granted);
        let stored = match order {
            Order::Adopt { ceiling, .. } => ceiling.clone(),
            Order::Birth { floor, .. } => reply_ceiling.or_else(|| floor.clone()),
            _ => reply_ceiling,
        };
        if let Some(ceiling) = stored {
            let _ = worker.ceiling.set(ceiling);
        }
        if let Err(error) = self.settle(&sid, Some(&worker)) {
            worker.dismiss();
            return Err(answer_line(id, Err(error)));
        }
        Ok((worker, reply))
    }

    fn take_ceiling_and_with_limits(
        &self,
        line: String,
        granted: limits::Granted,
    ) -> (String, Option<CeilingText>) {
        let Ok(mut reply) = serde_json::from_str::<Value>(&line) else {
            return (line, None);
        };
        let limits = serde_json::json!({
            "memory_mb": granted.memory_mb,
            "idle_secs": granted.idle_secs,
            "cgroup": self.0.cgroups.is_some(),
        });
        match reply.get_mut("result").and_then(Value::as_object_mut) {
            Some(result) => {
                let ceiling = result
                    .remove("ceiling")
                    .and_then(|value| serde_json::from_value::<CeilingText>(value).ok());
                result.insert("limits".to_string(), limits);
                (format!("{reply}\n"), ceiling)
            }
            None => (line, None),
        }
    }
}

fn group_name(role: &Role, birth: u64) -> String {
    match role {
        Role::Helper => format!("_helper-{birth}"),
        Role::Session(sid) if group_name_is_safe(sid) => format!("s-{sid}-{birth}"),
        Role::Session(_) => format!("x-{birth}"),
    }
}

fn group_name_is_safe(sid: &str) -> bool {
    sid.len() <= 64
        && sid.starts_with(|c: char| c.is_ascii_alphanumeric())
        && sid
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '_' | '-'))
}

#[expect(
    clippy::disallowed_methods,
    reason = "the monitor starts its own binary as a session worker; there is no session, policy or user command to funnel"
)]
fn start_process(
    control: UnixStream,
    self_cap: Option<u64>,
    abi_max: Option<&OsString>,
) -> std::io::Result<(i32, File)> {
    let (gate_read, gate_write) = std::io::pipe()?;
    let mut command = Command::new("/proc/self/exe");
    command.arg0("koa").arg("--worker");
    if let Some(memory_mb) = self_cap {
        command.arg("--self-cap").arg(memory_mb.to_string());
    }
    if let Some(max) = abi_max {
        command.env("KOA_LANDLOCK_ABI_MAX", max);
    }
    let child = command
        .stdin(Stdio::from(OwnedFd::from(control)))
        .stdout(Stdio::from(OwnedFd::from(gate_read)))
        .spawn()?;
    let pid = child.id() as i32;
    drop(child);
    Ok((pid, File::from(OwnedFd::from(gate_write))))
}

#[expect(
    clippy::disallowed_methods,
    reason = "the monitor runs its own binary as a one-shot janitor; there is no session, policy or user command to funnel"
)]
fn run_sweep() {
    if let Ok(mut child) = Command::new("/proc/self/exe")
        .arg0("koa")
        .arg("--sweep")
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .spawn()
    {
        let _ = child.wait();
    }
}

fn start_sweeper(interval: Duration, stop: Arc<(Mutex<bool>, Condvar)>) {
    let _ = thread::Builder::new().spawn(move || {
        let (state, wake) = &*stop;
        loop {
            run_sweep();
            let stopped = lock(state);
            let (next, _) = wake
                .wait_timeout_while(stopped, interval, |s| !*s)
                .unwrap_or_else(PoisonError::into_inner);
            if *next {
                return;
            }
        }
    });
}

#[expect(
    clippy::disallowed_methods,
    reason = "cgroup.kill belongs to the monitor and is written directly by path; no agent names it"
)]
fn kill_group(dir: &Path) {
    let kill_file = dir.join("cgroup.kill");
    if kill_file.exists() && std::fs::write(kill_file, "1").is_ok() {
        return;
    }
    let members = std::fs::read_to_string(dir.join("cgroup.procs")).unwrap_or_default();
    for pid in members
        .split_whitespace()
        .filter_map(|pid| pid.parse::<i32>().ok())
    {
        let _ = kill(Pid::from_raw(pid), Signal::SIGKILL);
    }
}

fn spawn_failure(e: std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::Spawn, &e, None)
}

fn await_supervisor(pid: Pid, worker: &Worker) -> std::io::Result<ExitStatus> {
    let ended = loop {
        match waitid(Id::Pid(pid), WaitPidFlag::WEXITED | WaitPidFlag::WNOWAIT) {
            Ok(status) => break status,
            Err(Errno::EINTR) => {}
            Err(e) => return Err(e.into()),
        }
    };
    *lock(&worker.pid) = None;
    let mut watch = lock(&worker.watch);
    watch.exited = true;
    worker.watch_wake.notify_all();
    loop {
        match waitpid(pid, None) {
            Ok(_) => break,
            Err(Errno::EINTR) => {}
            Err(e) => return Err(e.into()),
        }
    }
    exit_status(ended)
}

fn escalate(worker: Arc<Worker>, pid: Pid) {
    let mut watch = lock(&worker.watch);
    while !watch.exited && !watch.dismissed {
        watch = worker
            .watch_wake
            .wait(watch)
            .unwrap_or_else(PoisonError::into_inner);
    }
    let (watch, _) = worker
        .watch_wake
        .wait_timeout_while(watch, SUPERVISOR_WAIT + SUPERVISOR_MARGIN, |watch| {
            !watch.exited
        })
        .unwrap_or_else(PoisonError::into_inner);
    if watch.exited {
        return;
    }
    let _ = kill(pid, Signal::SIGCONT);
    drop(watch);
    worker.pulse();
    let watch = lock(&worker.watch);
    let (watch, _) = worker
        .watch_wake
        .wait_timeout_while(watch, SUPERVISOR_STOP_GRACE, |watch| !watch.exited)
        .unwrap_or_else(PoisonError::into_inner);
    if !watch.exited {
        let _ = killpg(pid, Signal::SIGKILL);
    }
}

fn exit_status(ended: WaitStatus) -> std::io::Result<ExitStatus> {
    match ended {
        WaitStatus::Exited(_, code) => Ok(ExitStatus::from_raw(code << 8)),
        WaitStatus::Signaled(_, signal, core) => {
            Ok(ExitStatus::from_raw(signal as i32 | (i32::from(core) << 7)))
        }
        _ => Err(std::io::Error::other("the supervisor did not exit")),
    }
}

struct ForkTicket(Arc<Worker>);

impl Drop for ForkTicket {
    fn drop(&mut self) {
        self.0.forks.fetch_sub(1, Ordering::SeqCst);
    }
}

struct Seat(Arc<AtomicUsize>);

impl Seat {
    fn take(open: &Arc<AtomicUsize>) -> Option<Self> {
        open.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_CONNECTIONS).then_some(n + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(open)))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn transient_accept(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error().map(Errno::from_raw),
        Some(
            Errno::EMFILE
                | Errno::ENFILE
                | Errno::ENOMEM
                | Errno::ENOBUFS
                | Errno::ECONNABORTED
                | Errno::EINTR
                | Errno::EPROTO
        )
    )
}

fn block_termination() {
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGTERM);
    mask.add(Signal::SIGINT);
    let _ = mask.thread_block();
}

fn watch_termination(monitor: Monitor) {
    let mut mask = SigSet::empty();
    mask.add(Signal::SIGTERM);
    mask.add(Signal::SIGINT);
    if mask.thread_block().is_err() {
        return;
    }
    let spawned = thread::Builder::new().spawn(move || {
        while mask.wait().is_err() {}
        monitor.leave();
        std::process::exit(0);
    });
    if spawned.is_err() {
        let _ = mask.thread_unblock();
    }
}

pub fn serve_stdio() -> Result<(), StructuredDiagnostic> {
    block_termination();
    let monitor = Monitor::start()?;
    watch_termination(monitor.clone());
    let outcome = monitor.serve(std::io::stdin(), std::io::stdout());
    monitor.leave();
    outcome
}

pub fn serve_socket(socket_path: &Path) -> Result<(), StructuredDiagnostic> {
    block_termination();
    let monitor = Monitor::start()?;
    watch_termination(monitor.clone());
    let bound = socket::bind_private(socket_path)?;
    let open = Arc::new(AtomicUsize::new(0));
    for stream in bound.listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(e) if transient_accept(&e) => {
                eprintln!("koa: accept failed, continuing: {e}");
                thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
            Err(e) => {
                monitor.leave();
                return Err(io_err(Code::SocketAccept)(e));
            }
        };
        if !socket::same_user(&stream) {
            continue;
        }
        let Some(seat) = Seat::take(&open) else {
            continue;
        };
        let monitor = monitor.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let _seat = seat;
            if let Ok(peer) = stream.try_clone() {
                let _ = monitor.serve(peer, stream);
            }
        });
        if let Err(e) = spawned {
            eprintln!("koa: cannot start a connection thread, dropping the connection: {e}");
            thread::sleep(ACCEPT_BACKOFF);
        }
    }
    Ok(())
}

#[cfg(test)]
#[path = "../tests/unit/monitor.rs"]
mod tests;
