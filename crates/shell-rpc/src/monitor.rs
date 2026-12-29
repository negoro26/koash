use std::collections::{BTreeMap, HashSet};
use std::ffi::{CString, OsString};
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::net::Shutdown;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::OsStringExt;
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, OnceLock, PoisonError};
use std::thread::{self};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, fcntl};
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};
use nix::sys::signal::{SigSet, Signal, kill};
use nix::sys::wait::waitpid;
use nix::unistd::Pid;
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;
use shell_core::value::{Code, StructuredDiagnostic};

use crate::cgroup::{Cgroups, Group};
use crate::handoff::MAX_OUTSTANDING;
use crate::limits;
use crate::link::{self, Order};
use crate::mebibytes::Mebibytes;
use crate::peer::{self, Origin};
use crate::protocol::{CeilingText, answer_line, diag, io_err, not_found};
use crate::socket;
use crate::supervisor;

mod connection;
mod life;

use life::{Life, Process};

const ABI_MAX_ENV: &str = "KOA_LANDLOCK_ABI_MAX";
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

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

const SIGABRT: i32 = 6;

enum MemoryCap {
    Group { hit: bool },
    Rlimit,
}

fn describe(status: std::io::Result<ExitStatus>, memory: Mebibytes, cap: MemoryCap) -> String {
    match status {
        Ok(status) => match (status.signal(), status.code()) {
            (Some(signal), _) if matches!(cap, MemoryCap::Group { hit: true }) => {
                format!("was killed by signal {signal} at its {memory} MiB memory limit")
            }
            (Some(SIGABRT), _) if matches!(cap, MemoryCap::Rlimit) => format!(
                "aborted (signal {SIGABRT}); under its {memory} MiB rlimit cap that is how a failed allocation ends a worker"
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
    given_policy: AtomicBool,
    mid_line: Duration,
    forks: AtomicUsize,
    rogue: AtomicUsize,
    life: Life,
}

impl Worker {
    fn gone(&self) -> bool {
        self.life.gone() || self.hung_up()
    }

    fn hung_up(&self) -> bool {
        let orders = lock(&self.orders);
        let mut watched = [PollFd::new(orders.as_fd(), PollFlags::empty())];
        poll(&mut watched, PollTimeout::ZERO).is_ok_and(|ready| ready > 0)
    }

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
        self.life.describe(EXIT_GRACE)
    }

    fn stall(&self) {
        self.stalled.store(true, Ordering::SeqCst);
        self.dismiss();
        self.life.terminate();
    }

    fn overrun(&self) {
        self.overran.store(true, Ordering::SeqCst);
        self.dismiss();
        self.life.terminate();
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
            self.life.terminate();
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
        self.life.dismiss();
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
    stop_sweep: (Mutex<bool>, Condvar),
    cgroups: Option<Cgroups>,
    next_group: AtomicU64,
    next_token: AtomicU64,
    table: Mutex<Table>,
    settled: Condvar,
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
        let abi_max = std::env::var_os(ABI_MAX_ENV);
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
        start_sweeper(sweep_interval, monitor.clone());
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
            let _ = helper.life.describe(LEAVE_GRACE);
        }
        if let Some(cgroups) = &self.0.cgroups {
            cgroups.leave();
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
            stop_sweep: (Mutex::new(false), Condvar::new()),
            cgroups,
            next_group: AtomicU64::new(1),
            next_token: AtomicU64::new(1),
            table: Mutex::new(Table::default()),
            settled: Condvar::new(),
            helper: Mutex::new(None),
        }))
    }

    fn helper(&self) -> Result<Arc<Worker>, StructuredDiagnostic> {
        let mut slot = lock(&self.0.helper);
        if let Some(worker) = slot.as_ref().filter(|worker| !worker.gone()) {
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
            given_policy: AtomicBool::new(false),
            mid_line: Duration::from_millis(self.0.mid_line_ms.load(Ordering::Relaxed)),
            forks: AtomicUsize::new(0),
            rogue: AtomicUsize::new(0),
            life: Life::default(),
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
        let (handoff, arrival) = mpsc::channel::<(Pid, Option<Group>)>();
        let watcher = Arc::clone(&worker);
        let monitor = self.clone();
        thread::Builder::new().spawn(move || {
            if let Ok((pid, group)) = arrival.recv() {
                let status = watcher.life.reap(pid);
                let cap = match self_cap {
                    Some(_) => MemoryCap::Rlimit,
                    None => MemoryCap::Group {
                        hit: group.as_ref().is_some_and(Group::hit_memory_limit),
                    },
                };
                let how = describe(status, granted.memory_mb, cap);
                if let Some(group) = &group {
                    group.kill_and_remove();
                }
                monitor.retire(&watcher);
                watcher.life.end(how);
            }
        })?;
        let abi_max = lock(&self.0.abi_max).clone();
        let refused = |e: std::io::Error, cgroups: &Cgroups| {
            eprintln!(
                "koa: session `{}`: cgroup under {} refused: {e}",
                role.label(),
                cgroups.base().display()
            );
            std::io::Error::other(format!("the session's cgroup could not be set up: {e}"))
        };
        let group = match self.0.cgroups.as_ref() {
            None => None,
            Some(cgroups) => {
                let name = group_name(&role, self.0.next_group.fetch_add(1, Ordering::Relaxed));
                let created = cgroups.create(&name, granted.memory_mb);
                Some(created.map_err(|e| refused(e, cgroups))?)
            }
        };
        let started = start_process(theirs, self_cap, abi_max.as_ref(), group.as_ref());
        let (pid, mut gate) = match started {
            Ok(started) => started,
            Err(e) => {
                if let Some(group) = &group {
                    group.kill_and_remove();
                }
                return Err(match self.0.cgroups.as_ref() {
                    Some(cgroups) => refused(e, cgroups),
                    None => e,
                });
            }
        };
        let dir = group.as_ref().map(|group| group.dir().to_path_buf());
        let escalator = Arc::clone(&worker);
        if thread::Builder::new()
            .spawn(move || escalator.life.escalate())
            .is_err()
        {
            let _ = kill(pid, Signal::SIGKILL);
            if let Some(group) = &group {
                group.kill_and_remove();
            }
            let _ = handoff.send((pid, None));
            return Err(std::io::Error::other(
                "the supervisor cannot be watched; a stopped supervisor would hold the session",
            ));
        }
        let _ = gate.write_all(&[supervisor::GO]);
        worker.life.start(Process {
            pid,
            group: dir,
            gate,
        });
        let _ = handoff.send((pid, group));
        Ok(worker)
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

    fn may_be_confined(&self, stream: &UnixStream) -> bool {
        let supervisor = match peer::origin(stream) {
            Origin::Outside => return false,
            Origin::Unknown => return true,
            Origin::Session { supervisor } => supervisor,
        };
        let table = lock(&self.0.table);
        let mine = table.live.values().find_map(|entry| match entry {
            Entry::Live(worker) if worker.life.is_led_by(supervisor) => Some(worker),
            _ => None,
        });
        mine.is_none_or(|worker| {
            worker.ceiling.get().is_some() || worker.given_policy.load(Ordering::SeqCst)
        })
    }

    fn lookup(&self, sid: &str) -> Option<Arc<Worker>> {
        let worker = self.listed(sid)?;
        if worker.gone() {
            self.retire(&worker);
            return self.listed(sid);
        }
        Some(worker)
    }

    fn listed(&self, sid: &str) -> Option<Arc<Worker>> {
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
        self.lookup(sid);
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
        let sid = unguessable_id().map_err(io_err(Code::Spawn))?;
        let mut table = lock(&self.0.table);
        if let Some(refusal) = self.full(&table) {
            return Err(refusal);
        }
        table.live.insert(sid.clone(), Entry::Starting);
        Ok(sid)
    }

    fn settle(&self, sid: &str, worker: Option<&Arc<Worker>>) -> Result<(), StructuredDiagnostic> {
        let mut table = lock(&self.0.table);
        let outcome = match worker {
            None => {
                table.live.remove(sid);
                Ok(())
            }
            Some(worker) if worker.gone() => {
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
        Role::Session(_) => format!("s-{birth}"),
    }
}

fn unguessable_id() -> std::io::Result<String> {
    let mut random = [0; 16];
    File::open("/dev/urandom")?.read_exact(&mut random)?;
    Ok(format!("sess-{:032x}", u128::from_ne_bytes(random)))
}

#[expect(
    clippy::disallowed_methods,
    reason = "the monitor starts its own binary as a session worker; there is no session, policy or user command to funnel"
)]
fn start_process(
    control: UnixStream,
    self_cap: Option<Mebibytes>,
    abi_max: Option<&OsString>,
    group: Option<&Group>,
) -> std::io::Result<(Pid, File)> {
    let (gate_read, gate_write) = std::io::pipe()?;
    let gate = File::from(OwnedFd::from(gate_write));
    let mut args = vec![OsString::from("--worker")];
    if let Some(memory) = self_cap {
        args.extend(["--self-cap".into(), memory.to_string().into()]);
    }
    if let Some(group) = group
        && let Ok(pid) = start_inside(group, &args, abi_max, control.as_fd(), gate_read.as_fd())
    {
        return Ok((pid, gate));
    }
    let mut command = Command::new("/proc/self/exe");
    command.arg0("koa").args(args);
    if let Some(max) = abi_max {
        command.env(ABI_MAX_ENV, max);
    }
    let child = command
        .stdin(Stdio::from(OwnedFd::from(control)))
        .stdout(Stdio::from(OwnedFd::from(gate_read)))
        .spawn()?;
    let pid = Pid::from_raw(child.id() as i32);
    drop(child);
    if let Some(group) = group
        && let Err(e) = group.admit(pid.as_raw() as u32)
    {
        let _ = kill(pid, Signal::SIGKILL);
        let _ = waitpid(pid, None);
        return Err(e);
    }
    Ok((pid, gate))
}

fn start_inside(
    group: &Group,
    args: &[OsString],
    abi_max: Option<&OsString>,
    stdin: BorrowedFd<'_>,
    stdout: BorrowedFd<'_>,
) -> std::io::Result<Pid> {
    let text = |bytes: Vec<u8>| CString::new(bytes).map_err(std::io::Error::other);
    let argv = std::iter::once(OsString::from("koa"))
        .chain(args.iter().cloned())
        .map(|arg| text(arg.into_vec()))
        .collect::<Result<Vec<_>, _>>()?;
    let env = std::env::vars_os()
        .filter(|(name, _)| abi_max.is_none() || name != ABI_MAX_ENV)
        .chain(abi_max.map(|max| (ABI_MAX_ENV.into(), max.clone())))
        .map(|(mut name, value)| {
            name.push("=");
            name.push(value);
            text(name.into_vec())
        })
        .collect::<Result<Vec<_>, _>>()?;
    group.start(&argv, &env, stdin, stdout)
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

fn start_sweeper(interval: Duration, monitor: Monitor) {
    let _ = thread::Builder::new().spawn(move || {
        let (state, wake) = &monitor.0.stop_sweep;
        loop {
            if let Some(cgroups) = &monitor.0.cgroups {
                cgroups.sweep_siblings();
            }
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

fn spawn_failure(e: std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::Spawn, &e, None)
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

/// A client may close its end of stdin and still wait for the answers. Once nobody reads stdout
/// either, the client is gone and whatever still runs for it has to end.
fn leave_with_reader(monitor: Monitor) {
    let _ = thread::Builder::new().spawn(move || {
        let stdout = std::io::stdout();
        let mut watched = [PollFd::new(stdout.as_fd(), PollFlags::empty())];
        loop {
            match poll(&mut watched, PollTimeout::NONE) {
                Err(Errno::EINTR) => {}
                Err(_) => return,
                Ok(_) => break,
            }
        }
        monitor.leave();
        std::process::exit(0);
    });
}

pub fn serve_stdio() -> Result<(), StructuredDiagnostic> {
    block_termination();
    let monitor = Monitor::start()?;
    watch_termination(monitor.clone());
    let watched = monitor.clone();
    let outcome = monitor.serve(std::io::stdin(), std::io::stdout(), || {
        leave_with_reader(watched);
    });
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
        if monitor.may_be_confined(&stream) {
            eprintln!("koa: refused a connection from inside a confined session");
            continue;
        }
        let Some(seat) = Seat::take(&open) else {
            continue;
        };
        let monitor = monitor.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let _seat = seat;
            if let Ok(peer) = stream.try_clone() {
                let _ = monitor.serve(peer, stream, || {});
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
