use std::collections::{BTreeMap, HashMap, HashSet, VecDeque};
use std::ffi::OsString;
use std::io::Read;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU8, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nix::sys::signal::{SigHandler, Signal, signal};
use nix::sys::termios::{Termios, tcgetattr};
use nix::unistd::{Pid, getpgrp, isatty, setpgid, tcgetpgrp, tcsetpgrp};
use serde::{Deserialize, Serialize};
use shell_value::{StructuredDiagnostic, TaintLevel};

use crate::cow::CowWorkspace;
use crate::env::SessionEnv;
use crate::fs_util::reflink_or_copy;
use crate::kill::KillSwitch;
use crate::landlock::{LandlockStatus, SandboxPolicy};
use crate::undo_store::{Snapshot, SnapshotError, UndoStore};

fn restore_mode(path: &Path, mode: u32) -> Result<(), StructuredDiagnostic> {
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
        .map_err(|e| StructuredDiagnostic::from_io("E_ROLLBACK", &e, None))
}

fn next_session_uid() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
}

fn undo_store_for(root: PathBuf, uid: u64) -> UndoStore {
    UndoStore::new(root, format!("{}-{uid}", std::process::id()))
}

const CAPTURE_LIMIT: &str = "capture limit exceeded";

fn stat_for_capture(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("cannot stat {}: {e}", path.display())),
    }
}

fn save_state(
    store: &mut UndoStore,
    path: &Path,
    meta: Option<&std::fs::Metadata>,
    copy_budget: u64,
) -> Result<Preimage, String> {
    let Some(meta) = meta else {
        return Ok(Preimage::Absent);
    };
    let mode = meta.mode() & 0o7777;
    if meta.is_dir() {
        return Ok(Preimage::Dir { mode });
    }
    if !meta.is_file() {
        return Err(format!(
            "{} is not a regular file or directory",
            path.display()
        ));
    }
    match store.snapshot(path, meta.len(), copy_budget) {
        Ok(snapshot) => Ok(Preimage::File { snapshot, mode }),
        Err(SnapshotError::OverBudget) => Err(CAPTURE_LIMIT.to_string()),
        Err(SnapshotError::Io(e)) => Err(format!("cannot snapshot {}: {e}", path.display())),
    }
}

fn restore_state(path: &Path, state: &Preimage) -> Result<(), StructuredDiagnostic> {
    match state {
        Preimage::File { snapshot, mode } => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            reflink_or_copy(snapshot.path(), path)
                .map_err(|e| StructuredDiagnostic::from_io("E_ROLLBACK", &e, None))?;
            restore_mode(path, *mode)?;
        }
        Preimage::Dir { mode } => {
            std::fs::create_dir_all(path)
                .map_err(|e| StructuredDiagnostic::from_io("E_ROLLBACK", &e, None))?;
            restore_mode(path, *mode)?;
        }
        Preimage::Absent => match std::fs::symlink_metadata(path) {
            Ok(meta) if meta.is_dir() => {
                let _ = std::fs::remove_dir_all(path);
            }
            Ok(_) => {
                let _ = std::fs::remove_file(path);
            }
            Err(_) => {}
        },
    }
    Ok(())
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum JobState {
    Running,
    Stopped,
    Done(i32),
}

#[derive(Debug, Clone)]
pub struct Job {
    pub id: usize,
    pub pgid: Pid,
    pub pids: Vec<Pid>,
    pub last_pid: Option<Pid>,
    pub last_status: Option<i32>,
    pub command: String,
    pub state: JobState,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct SessionSnapshot {
    pub cwd: PathBuf,
    pub env: BTreeMap<String, String>,
    pub last_status: i32,
    pub mutated_files: Vec<String>,
}

#[derive(Debug)]
pub enum Preimage {
    Absent,
    File { snapshot: Snapshot, mode: u32 },
    Dir { mode: u32 },
}

impl Preimage {
    fn copied_bytes(&self) -> u64 {
        match self {
            Self::File { snapshot, .. } => snapshot.copied_bytes(),
            Self::Absent | Self::Dir { .. } => 0,
        }
    }
}

const TX_CAPTURE_MAX_COPY_BYTES: u64 = 64 * 1024 * 1024;
const TX_CAPTURE_MAX_ENTRIES: usize = 10_000;
const LEDGER_MAX_RECORDS: usize = 50;

#[derive(Debug, Clone, PartialEq, Eq)]
enum PostFingerprint {
    Absent,
    File { len: u64, mode: u32, hash: u128 },
    Dir { mode: u32, entries: Vec<OsString> },
    Unverifiable,
}

fn hash_file_128(path: &Path) -> std::io::Result<u128> {
    let mut file = std::fs::File::open(path)?;
    let mut buf = [0u8; 16 * 1024];
    let mut h1: u64 = 0xcbf2_9ce4_8422_2325;
    let mut h2: u64 = 0x8422_2325_cbf2_9ce4;
    let mut total: u64 = 0;
    loop {
        let n = file.read(&mut buf)?;
        if n == 0 {
            break;
        }
        total = total.wrapping_add(n as u64);
        for &b in &buf[..n] {
            h1 ^= u64::from(b);
            h1 = h1.wrapping_mul(0x0000_0100_0000_01b3);
            h2 = h2.wrapping_add(u64::from(b) ^ 0x9e37_79b9_7f4a_7c15);
            h2 = (h2 ^ (h2 >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        }
    }
    h2 ^= total;
    h2 = (h2 ^ (h2 >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    Ok((u128::from(h1) << 64) | u128::from(h2))
}

fn capture_fingerprint(path: &Path, remaining_bytes: &mut u64) -> PostFingerprint {
    let meta = match std::fs::symlink_metadata(path) {
        Ok(m) => m,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return PostFingerprint::Absent,
        Err(_) => return PostFingerprint::Unverifiable,
    };
    let mode = meta.mode() & 0o7777;
    if meta.is_dir() {
        let Ok(rd) = std::fs::read_dir(path) else {
            return PostFingerprint::Unverifiable;
        };
        let mut entries = Vec::new();
        for item in rd {
            let Ok(entry) = item else {
                return PostFingerprint::Unverifiable;
            };
            if entries.len() >= TX_CAPTURE_MAX_ENTRIES {
                return PostFingerprint::Unverifiable;
            }
            entries.push(entry.file_name());
        }
        entries.sort();
        return PostFingerprint::Dir { mode, entries };
    }
    if !meta.is_file() || meta.len() > *remaining_bytes {
        return PostFingerprint::Unverifiable;
    }
    *remaining_bytes -= meta.len();
    match hash_file_128(path) {
        Ok(hash) => PostFingerprint::File {
            len: meta.len(),
            mode,
            hash,
        },
        Err(_) => PostFingerprint::Unverifiable,
    }
}

fn fingerprint_matches(path: &Path, expected: &PostFingerprint) -> bool {
    if matches!(expected, PostFingerprint::Unverifiable) {
        return false;
    }
    let mut budget = TX_CAPTURE_MAX_COPY_BYTES;
    capture_fingerprint(path, &mut budget) == *expected
}

#[derive(Debug)]
pub struct TxRecord {
    pub id: String,
    pub command: String,
    pub preimages: Vec<(PathBuf, Preimage)>,
    pub opaque_after: Option<String>,
    opaque_capture_failed: bool,
    postimages: Option<Vec<(PathBuf, PostFingerprint)>>,
    index: HashMap<PathBuf, usize>,
    copied_bytes: u64,
}

#[derive(Debug)]
struct RedoRecord {
    txs: Vec<TxRecord>,
    replaced: Vec<(PathBuf, Preimage)>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FlowControl {
    Break(usize),
    Continue(usize),
    Return(i32),
}

#[derive(Debug, Clone, Default)]
pub struct CallFrame {
    pub positional: Vec<String>,
    pub saved_locals: Vec<(String, Option<String>)>,
}

pub struct Session {
    pub cwd: PathBuf,
    pub env: SessionEnv,
    pub last_status: i32,
    pub interactive: bool,
    pub shell_pgid: Pid,
    pub saved_termios: Mutex<Option<Termios>>,
    pub tty: Option<OwnedFd>,
    pub jobs: Vec<Job>,
    pub finished_jobs: Vec<(usize, Pid, i32)>,
    pub next_job_id: usize,
    pub should_exit: Option<i32>,
    pub mutated_files: Vec<String>,
    pub read_files: Vec<String>,
    pub sandbox: SandboxPolicy,
    landlock_status: AtomicU8,
    pub tx_log: Vec<TxRecord>,
    redo_log: Vec<RedoRecord>,
    opaque_floor: Option<String>,
    undo_store: UndoStore,
    pub next_tx_id: usize,
    pub taint: TaintLevel,
    pub cow: Option<CowWorkspace>,
    pub last_active_at: Instant,
    pub idle_ttl: Duration,
    pub ephemeral: bool,
    pub parent_id: Option<String>,
    pub kill: KillSwitch,
    pub uid: u64,
    reports: Vec<StructuredDiagnostic>,
    fallback_noticed: HashSet<String>,
    pub aliases: BTreeMap<String, String>,
    pub functions: BTreeMap<String, Arc<shell_syntax::Command>>,
    pub call_stack: Vec<CallFrame>,
    pub loop_depth: usize,
    pub source_depth: usize,
    pub errexit_guard: usize,
    pub tx_depth: usize,
    pub flow_control: Option<FlowControl>,
    pub stdin_lines: Option<VecDeque<String>>,
    pub dir_stack: Vec<PathBuf>,
    pub errexit: bool,
    pub pipefail: bool,
    pub noglob: bool,
    pub nounset: bool,
    pub unbound_status: i32,
}

impl Session {
    pub fn new(interactive: bool) -> Result<Self, StructuredDiagnostic> {
        let cwd = std::env::current_dir()
            .map_err(|e| StructuredDiagnostic::from_io("E_GETCWD", &e, None))?;
        let mut env = SessionEnv::new();
        if env.get("PWD").is_none() {
            env.insert("PWD".to_string(), cwd.to_string_lossy().into_owned());
        }
        if env.get("HOSTNAME").is_none()
            && let Ok(host) = std::fs::read_to_string("/proc/sys/kernel/hostname")
        {
            let trimmed = host.trim();
            if !trimmed.is_empty() {
                env.insert("HOSTNAME".to_string(), trimmed.to_string());
            }
        }

        let stdin = std::io::stdin();
        let is_tty = isatty(0).unwrap_or(false);
        let interactive_tty = interactive && is_tty;
        let tty = if interactive_tty {
            let fd = stdin
                .as_fd()
                .try_clone_to_owned()
                .map_err(|e| StructuredDiagnostic::from_io("E_TTY", &e, None))?;
            Some(fd)
        } else {
            None
        };

        let mut shell_pgid = getpgrp();
        let mut saved_termios = None;

        if interactive_tty {
            loop {
                let fg_pgid = tcgetpgrp(&stdin).unwrap_or(shell_pgid);
                if fg_pgid == shell_pgid {
                    break;
                }
                let _ = nix::sys::signal::killpg(shell_pgid, Some(Signal::SIGTTIN));
            }

            unsafe {
                let _ = signal(Signal::SIGINT, SigHandler::SigIgn);
                let _ = signal(Signal::SIGQUIT, SigHandler::SigIgn);
                let _ = signal(Signal::SIGTSTP, SigHandler::SigIgn);
                let _ = signal(Signal::SIGTTIN, SigHandler::SigIgn);
                let _ = signal(Signal::SIGTTOU, SigHandler::SigIgn);
            }

            let my_pid = nix::unistd::getpid();
            if shell_pgid != my_pid {
                let _ = setpgid(my_pid, my_pid);
                shell_pgid = my_pid;
            }
            let _ = tcsetpgrp(&stdin, shell_pgid);
            saved_termios = tcgetattr(&stdin).ok();
        }

        let uid = next_session_uid();
        let undo_store = undo_store_for(cwd.clone(), uid);
        Ok(Self {
            cwd,
            env,
            last_status: 0,
            interactive: interactive_tty,
            shell_pgid,
            saved_termios: Mutex::new(saved_termios),
            tty,
            jobs: Vec::new(),
            finished_jobs: Vec::new(),
            next_job_id: 1,
            should_exit: None,
            mutated_files: Vec::new(),
            read_files: Vec::new(),
            sandbox: SandboxPolicy::default(),
            landlock_status: AtomicU8::new(LandlockStatus::NotRequested.to_u8()),
            tx_log: Vec::new(),
            redo_log: Vec::new(),
            opaque_floor: None,
            undo_store,
            next_tx_id: 1,
            taint: TaintLevel::TrustedLocal,
            cow: None,
            last_active_at: Instant::now(),
            idle_ttl: Duration::from_secs(900),
            ephemeral: false,
            parent_id: None,
            kill: KillSwitch::default(),
            uid,
            reports: Vec::new(),
            fallback_noticed: HashSet::new(),
            aliases: BTreeMap::new(),
            functions: BTreeMap::new(),
            call_stack: Vec::new(),
            loop_depth: 0,
            source_depth: 0,
            errexit_guard: 0,
            tx_depth: 0,
            flow_control: None,
            stdin_lines: None,
            dir_stack: Vec::new(),
            errexit: false,
            pipefail: false,
            noglob: false,
            nounset: false,
            unbound_status: 1,
        })
    }

    pub fn report(&mut self, diag: StructuredDiagnostic) {
        self.reports.push(diag);
    }

    pub fn record_read(&mut self, path: &Path) {
        let entry = path.to_string_lossy().into_owned();
        if !self.read_files.contains(&entry) {
            self.read_files.push(entry);
        }
    }

    pub fn check_write_allowed(&self, path: &Path) -> Result<(), StructuredDiagnostic> {
        self.sandbox.check_write(path)
    }

    pub fn record_landlock_status(&self, status: LandlockStatus) {
        self.landlock_status
            .store(status.to_u8(), Ordering::Relaxed);
    }

    pub fn landlock_status(&self) -> LandlockStatus {
        LandlockStatus::from_u8(self.landlock_status.load(Ordering::Relaxed))
    }

    pub fn positional(&self) -> &[String] {
        self.call_stack
            .last()
            .map_or(&[], |frame| frame.positional.as_slice())
    }

    pub fn push_frame(&mut self, positional: Vec<String>) {
        self.call_stack.push(CallFrame {
            positional,
            saved_locals: Vec::new(),
        });
    }

    pub fn pop_frame(&mut self) {
        if let Some(frame) = self.call_stack.pop() {
            for (name, prev) in frame.saved_locals {
                match prev {
                    Some(val) => {
                        self.env.insert(name, val);
                    }
                    None => {
                        self.env.remove(&name);
                    }
                }
            }
        }
    }

    pub fn declare_local(&mut self, name: &str, value: Option<String>) {
        if let Some(frame) = self.call_stack.last_mut()
            && !frame.saved_locals.iter().any(|(k, _)| k == name)
        {
            let prev = self.env.get(name);
            frame.saved_locals.push((name.to_string(), prev));
        }
        if let Some(val) = value {
            self.env.insert_str(name, &val);
        }
    }

    pub fn shift_positional(&mut self, n: usize) -> bool {
        let Some(frame) = self.call_stack.last_mut() else {
            return n == 0;
        };
        if n > frame.positional.len() {
            return false;
        }
        frame.positional.drain(..n);
        true
    }

    pub fn take_reports(&mut self) -> Vec<StructuredDiagnostic> {
        std::mem::take(&mut self.reports)
    }

    pub fn parse(&self, src: &str) -> Result<shell_syntax::Program, shell_syntax::SyntaxError> {
        if self.aliases.is_empty() {
            return shell_syntax::parse(src);
        }
        let expanded = shell_syntax::expand_aliases(src, |name| self.aliases.get(name).cloned());
        shell_syntax::parse(&expanded).map_err(|mut err| {
            if expanded != src {
                err.span = shell_syntax::Span::new(0, src.len());
                err.message = format!("{} (after alias expansion)", err.message);
            }
            err
        })
    }

    pub fn first_fallback(&mut self, command: &str) -> bool {
        self.fallback_noticed.insert(command.to_string())
    }

    pub fn fork_detached(&self) -> Self {
        let uid = next_session_uid();
        Self {
            cwd: self.cwd.clone(),
            env: self.env.clone(),
            last_status: self.last_status,
            interactive: false,
            shell_pgid: self.shell_pgid,
            saved_termios: Mutex::new(None),
            tty: None,
            jobs: Vec::new(),
            finished_jobs: Vec::new(),
            next_job_id: 1,
            should_exit: None,
            mutated_files: Vec::new(),
            read_files: Vec::new(),
            sandbox: self.sandbox.clone(),
            landlock_status: AtomicU8::new(LandlockStatus::NotRequested.to_u8()),
            tx_log: Vec::new(),
            redo_log: Vec::new(),
            opaque_floor: None,
            undo_store: undo_store_for(self.cwd.clone(), uid),
            next_tx_id: self.next_tx_id,
            taint: self.taint,
            cow: None,
            last_active_at: Instant::now(),
            idle_ttl: Duration::from_secs(300),
            ephemeral: true,
            parent_id: None,
            kill: KillSwitch::default(),
            uid,
            reports: Vec::new(),
            fallback_noticed: HashSet::new(),
            aliases: self.aliases.clone(),
            functions: self.functions.clone(),
            call_stack: self.call_stack.clone(),
            loop_depth: 0,
            source_depth: 0,
            errexit_guard: 0,
            tx_depth: 0,
            flow_control: None,
            stdin_lines: None,
            dir_stack: self.dir_stack.clone(),
            errexit: self.errexit,
            pipefail: self.pipefail,
            noglob: self.noglob,
            nounset: self.nounset,
            unbound_status: self.unbound_status,
        }
    }

    pub fn fork_isolated(
        &self,
        parent_id: Option<String>,
        new_id: &str,
    ) -> Result<Self, StructuredDiagnostic> {
        let mut child = self.fork_detached();
        child.parent_id = parent_id;
        child.cow = Some(CowWorkspace::new(&self.cwd, new_id)?);
        Ok(child)
    }

    pub fn touch(&mut self) {
        self.last_active_at = Instant::now();
    }

    pub fn is_expired(&self) -> bool {
        self.jobs.is_empty() && self.last_active_at.elapsed() > self.idle_ttl
    }

    pub fn snapshot(&self) -> Result<String, StructuredDiagnostic> {
        let snap = SessionSnapshot {
            cwd: self.cwd.clone(),
            env: self.env.materialize(),
            last_status: self.last_status,
            mutated_files: self.mutated_files.clone(),
        };
        serde_json::to_string(&snap)
            .map_err(|e| StructuredDiagnostic::new("E_SNAPSHOT", e.to_string(), None, None))
    }

    pub fn restore(json: &str) -> Result<Self, StructuredDiagnostic> {
        let snap: SessionSnapshot = serde_json::from_str(json)
            .map_err(|e| StructuredDiagnostic::new("E_RESTORE", e.to_string(), None, None))?;
        let uid = next_session_uid();
        let undo_store = undo_store_for(snap.cwd.clone(), uid);
        Ok(Self {
            cwd: snap.cwd,
            env: SessionEnv::from_map(snap.env),
            last_status: snap.last_status,
            interactive: false,
            shell_pgid: getpgrp(),
            saved_termios: Mutex::new(None),
            tty: None,
            jobs: Vec::new(),
            finished_jobs: Vec::new(),
            next_job_id: 1,
            should_exit: None,
            mutated_files: snap.mutated_files,
            read_files: Vec::new(),
            sandbox: SandboxPolicy::default(),
            landlock_status: AtomicU8::new(LandlockStatus::NotRequested.to_u8()),
            tx_log: Vec::new(),
            redo_log: Vec::new(),
            opaque_floor: None,
            undo_store,
            next_tx_id: 1,
            taint: TaintLevel::TrustedLocal,
            cow: None,
            last_active_at: Instant::now(),
            idle_ttl: Duration::from_secs(900),
            ephemeral: false,
            parent_id: None,
            kill: KillSwitch::default(),
            uid,
            reports: Vec::new(),
            fallback_noticed: HashSet::new(),
            aliases: BTreeMap::new(),
            functions: BTreeMap::new(),
            call_stack: Vec::new(),
            loop_depth: 0,
            source_depth: 0,
            errexit_guard: 0,
            tx_depth: 0,
            flow_control: None,
            stdin_lines: None,
            dir_stack: Vec::new(),
            errexit: false,
            pipefail: false,
            noglob: false,
            nounset: false,
            unbound_status: 1,
        })
    }

    pub fn begin_tx(&mut self, command: impl Into<String>) -> String {
        self.finish_tx();
        if self.tx_log.len() >= LEDGER_MAX_RECORDS {
            self.tx_log.remove(0);
        }
        let id = format!("tx_{:03}", self.next_tx_id);
        self.next_tx_id += 1;
        self.tx_log.push(TxRecord {
            id: id.clone(),
            command: command.into(),
            preimages: Vec::new(),
            opaque_after: None,
            opaque_capture_failed: false,
            postimages: None,
            index: HashMap::new(),
            copied_bytes: 0,
        });
        id
    }

    pub fn record_preimage(&mut self, path: &Path) -> bool {
        match self.capture_one(path) {
            Ok(_) => true,
            Err(reason) => {
                self.mark_capture_failed(&reason);
                false
            }
        }
    }

    pub fn record_tree(&mut self, path: &Path) -> bool {
        let mut pending = vec![path.to_path_buf()];
        while let Some(next) = pending.pop() {
            match self.capture_one(&next) {
                Ok(false) => {}
                Ok(true) => match std::fs::read_dir(&next) {
                    Ok(entries) => {
                        for entry in entries {
                            match entry {
                                Ok(entry) => pending.push(entry.path()),
                                Err(e) => {
                                    self.mark_capture_failed(&format!(
                                        "cannot read {}: {e}",
                                        next.display()
                                    ));
                                    return false;
                                }
                            }
                        }
                    }
                    Err(e) => {
                        self.mark_capture_failed(&format!("cannot read {}: {e}", next.display()));
                        return false;
                    }
                },
                Err(reason) => {
                    self.mark_capture_failed(&reason);
                    return false;
                }
            }
        }
        true
    }

    fn capture_one(&mut self, path: &Path) -> Result<bool, String> {
        let Some(tx) = self.tx_log.last_mut() else {
            return Ok(false);
        };
        let meta = stat_for_capture(path)?;
        if let Some(&idx) = tx.index.get(path) {
            let was_dir = matches!(tx.preimages[idx].1, Preimage::Dir { .. });
            return Ok(was_dir && meta.is_some_and(|m| m.is_dir()));
        }
        if tx.preimages.len() >= TX_CAPTURE_MAX_ENTRIES {
            return Err(CAPTURE_LIMIT.to_string());
        }
        let pre = save_state(
            &mut self.undo_store,
            path,
            meta.as_ref(),
            TX_CAPTURE_MAX_COPY_BYTES.saturating_sub(tx.copied_bytes),
        )?;
        let descend = matches!(pre, Preimage::Dir { .. });
        tx.copied_bytes += pre.copied_bytes();
        tx.index.insert(path.to_path_buf(), tx.preimages.len());
        tx.preimages.push((path.to_path_buf(), pre));
        self.redo_log.clear();
        self.opaque_floor = None;
        Ok(descend)
    }

    pub fn record_output_target(&mut self, path: &Path) -> bool {
        let stateless = std::fs::metadata(path).is_ok_and(|m| {
            let kind = m.file_type();
            kind.is_char_device() || kind.is_fifo()
        });
        stateless || self.record_preimage(path)
    }

    fn mark_capture_failed(&mut self, reason: &str) {
        let command = self
            .tx_log
            .last()
            .map(|t| t.command.clone())
            .unwrap_or_default();
        self.mark_opaque_inner(format!("{command}: {reason}"), true);
    }

    pub fn mark_opaque(&mut self, what: String) {
        self.mark_opaque_inner(what, false);
    }

    fn mark_opaque_inner(&mut self, what: String, capture_failed: bool) {
        self.redo_log.clear();
        match self.tx_log.last_mut() {
            Some(tx) => {
                if capture_failed {
                    tx.opaque_capture_failed = true;
                }
                if tx.opaque_after.is_none() {
                    tx.opaque_after = Some(what);
                }
            }
            None => {
                if self.opaque_floor.is_none() {
                    self.opaque_floor = Some(what);
                }
            }
        }
    }

    pub fn finish_tx(&mut self) {
        if self.tx_log.last().is_some_and(|t| t.preimages.is_empty())
            && let Some(empty) = self.tx_log.pop()
        {
            if let Some(what) = empty.opaque_after {
                self.mark_opaque_inner(what, empty.opaque_capture_failed);
            }
            return;
        }
        if let Some(tx) = self.tx_log.last_mut()
            && tx.postimages.is_none()
            && tx.opaque_after.is_none()
        {
            let mut budget = TX_CAPTURE_MAX_COPY_BYTES;
            let posts = tx
                .preimages
                .iter()
                .map(|(p, _)| (p.clone(), capture_fingerprint(p, &mut budget)))
                .collect();
            tx.postimages = Some(posts);
        }
    }

    pub fn rollback_tx(&mut self, tx_id: &str) -> Result<usize, StructuredDiagnostic> {
        let pos = self
            .tx_log
            .iter()
            .position(|t| t.id == tx_id)
            .ok_or_else(|| {
                StructuredDiagnostic::new(
                    "E_TX_NOT_FOUND",
                    format!("transaction `{tx_id}` not found"),
                    None,
                    None,
                )
            })?;
        for tx in self.tx_log[pos..].iter().rev() {
            for (path, _) in tx.preimages.iter().rev() {
                self.sandbox.check_write(path)?;
            }
        }
        let drained: Vec<TxRecord> = self.tx_log.drain(pos..).collect();
        // Rollback does not undo what an external did after these records, so the marker keeps guarding the new top.
        if let Some((what, cap_failed)) = drained
            .iter()
            .rev()
            .find_map(|t| t.opaque_after.clone().map(|w| (w, t.opaque_capture_failed)))
        {
            self.mark_opaque_inner(what, cap_failed);
        }
        let replaced = self.save_replaced(&drained);
        let mut restored = 0usize;
        for tx in drained.iter().rev() {
            for (path, pre) in tx.preimages.iter().rev() {
                restore_state(path, pre)?;
                restored += 1;
            }
        }
        if let Some(replaced) = replaced {
            if self.redo_log.len() >= LEDGER_MAX_RECORDS {
                self.redo_log.remove(0);
            }
            self.redo_log.push(RedoRecord {
                txs: drained,
                replaced,
            });
        }
        Ok(restored)
    }

    fn save_replaced(&mut self, txs: &[TxRecord]) -> Option<Vec<(PathBuf, Preimage)>> {
        let mut saved: Vec<(PathBuf, Preimage)> = Vec::new();
        let mut seen: HashSet<PathBuf> = HashSet::new();
        let mut copied = 0u64;
        // Restoring an absent path deletes whatever is there, including a whole tree. Those roots
        // go first so a plain visit of the same path from another record cannot hide its children.
        let mut roots: Vec<(&PathBuf, bool)> = txs
            .iter()
            .flat_map(|t| &t.preimages)
            .map(|(path, pre)| (path, matches!(pre, Preimage::Absent)))
            .collect();
        roots.sort_by_key(|&(_, descend)| !descend);
        for (root, descend) in roots {
            let mut pending = vec![root.clone()];
            while let Some(path) = pending.pop() {
                if !seen.insert(path.clone()) {
                    continue;
                }
                if saved.len() >= TX_CAPTURE_MAX_ENTRIES {
                    return None;
                }
                let meta = stat_for_capture(&path).ok()?;
                let state = save_state(
                    &mut self.undo_store,
                    &path,
                    meta.as_ref(),
                    TX_CAPTURE_MAX_COPY_BYTES.saturating_sub(copied),
                )
                .ok()?;
                copied += state.copied_bytes();
                if descend && matches!(state, Preimage::Dir { .. }) {
                    for entry in std::fs::read_dir(&path).ok()? {
                        pending.push(entry.ok()?.path());
                    }
                }
                saved.push((path, state));
            }
        }
        Some(saved)
    }

    pub fn redo_last(&mut self) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.finish_tx();
        let Some(record) = self.redo_log.last() else {
            return Ok(None);
        };
        for (path, _) in record.replaced.iter().rev() {
            self.sandbox.check_write(path)?;
        }
        let Some(record) = self.redo_log.pop() else {
            return Ok(None);
        };
        let mut restored = 0usize;
        for (path, state) in record.replaced.iter().rev() {
            restore_state(path, state)?;
            restored += 1;
        }
        let first = record.txs.first().map(|t| t.id.clone()).unwrap_or_default();
        self.tx_log.extend(record.txs);
        if self.tx_log.len() > LEDGER_MAX_RECORDS {
            self.tx_log.drain(..self.tx_log.len() - LEDGER_MAX_RECORDS);
        }
        Ok(Some((first, restored)))
    }

    pub fn redo_depth(&self) -> usize {
        self.redo_log.len()
    }

    pub fn undo_last(&mut self) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.undo_last_force(false)
    }

    pub fn undo_last_force(
        &mut self,
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.finish_tx();
        let Some(last) = self.tx_log.last() else {
            if let Some(cmd) = &self.opaque_floor {
                return Err(StructuredDiagnostic::new(
                    "E_TX_OPAQUE",
                    format!("\"{cmd}\" ran and is not undoable; nothing is recorded before it"),
                    None,
                    None,
                ));
            }
            return Ok(None);
        };
        if let Some(cmd) = &last.opaque_after
            && !force
        {
            let verified_clean = !last.opaque_capture_failed
                && last.postimages.as_ref().is_some_and(|posts| {
                    posts.iter().all(|(path, fp)| fingerprint_matches(path, fp))
                });
            if !verified_clean {
                let drifted: Vec<String> = last
                    .postimages
                    .as_ref()
                    .map(|posts| {
                        posts
                            .iter()
                            .filter(|(path, fp)| !fingerprint_matches(path, fp))
                            .map(|(path, _)| path.display().to_string())
                            .collect()
                    })
                    .unwrap_or_default();
                let detail = if drifted.is_empty() {
                    format!(
                        "\"{cmd}\" ran after {id} and is not undoable; run \"undo --force\" or \"rollback {id}\" to revert {id} anyway",
                        id = last.id
                    )
                } else {
                    format!(
                        "\"{cmd}\" modified {} after {id}; run \"undo --force\" or \"rollback {id}\" to overwrite external changes",
                        drifted.join(", "),
                        id = last.id
                    )
                };
                return Err(StructuredDiagnostic::new("E_TX_OPAQUE", detail, None, None));
            }
        }
        let last = last.id.clone();
        let count = self.rollback_tx(&last)?;
        Ok(Some((last, count)))
    }

    pub fn record_mutation(&mut self, path: impl Into<String>) {
        let p = path.into();
        if !self.mutated_files.contains(&p) {
            self.mutated_files.push(p);
        }
    }

    pub fn add_job(
        &mut self,
        pgid: Pid,
        pids: Vec<Pid>,
        last_pid: Option<Pid>,
        last_status: Option<i32>,
        command: String,
        state: JobState,
    ) -> usize {
        let id = self.next_job_id;
        self.next_job_id += 1;
        self.jobs.push(Job {
            id,
            pgid,
            last_pid,
            last_status,
            pids,
            command,
            state,
        });
        self.publish_job_groups();
        id
    }

    pub fn remove_job(&mut self, id: usize) {
        self.jobs.retain(|j| j.id != id);
        self.publish_job_groups();
    }

    pub fn publish_job_groups(&self) {
        let own = getpgrp();
        crate::job_signals::publish(
            self.jobs
                .iter()
                .filter(|j| j.pgid != own)
                .map(|j| j.pgid.as_raw()),
        );
    }

    pub fn give_terminal(&self, pgid: Pid) {
        if let Some(tty) = &self.tty {
            let _ = tcsetpgrp(tty, pgid);
        }
    }

    pub fn restore_terminal(&self) {
        let Some(tty) = &self.tty else {
            return;
        };
        let _ = tcsetpgrp(tty, self.shell_pgid);
        if let Ok(guard) = self.saved_termios.lock()
            && let Some(termios) = &*guard
        {
            let _ =
                nix::sys::termios::tcsetattr(tty, nix::sys::termios::SetArg::TCSADRAIN, termios);
        }
    }
}
