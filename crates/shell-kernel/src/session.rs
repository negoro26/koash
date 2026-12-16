use std::collections::{BTreeMap, HashMap, HashSet};
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use nix::sys::signal::{SigHandler, Signal, signal};
use nix::sys::termios::{Termios, tcgetattr};
use nix::unistd::{Pid, getpgrp, isatty, setpgid, tcgetpgrp, tcsetpgrp};
use serde::{Deserialize, Serialize};
use shell_syntax::ast::{FunctionDef, Name};
use shell_value::{StructuredDiagnostic, TaintLevel};

use crate::cow::CowWorkspace;
use crate::fs_util::reflink_or_copy;
use crate::io::Fds;
use crate::kill::KillSwitch;
use crate::undo_store::{Snapshot, SnapshotError, UndoStore};
use crate::vars::{Vars, VarsSnapshot};

fn rollback_error(e: std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io("E_ROLLBACK", &e, None)
}

fn next_session_uid() -> u64 {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    NEXT.fetch_add(1, Ordering::Relaxed)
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
    let mode = match state {
        Preimage::File { snapshot, mode } => {
            if let Some(parent) = path.parent() {
                let _ = std::fs::create_dir_all(parent);
            }
            reflink_or_copy(snapshot.path(), path).map_err(rollback_error)?;
            *mode
        }
        Preimage::Dir { mode } => {
            std::fs::create_dir_all(path).map_err(rollback_error)?;
            *mode
        }
        Preimage::Absent => {
            if let Ok(meta) = std::fs::symlink_metadata(path) {
                let _ = if meta.is_dir() {
                    std::fs::remove_dir_all(path)
                } else {
                    std::fs::remove_file(path)
                };
            }
            return Ok(());
        }
    };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode)).map_err(rollback_error)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Flow {
    #[default]
    Next,
    Break(u32),
    Continue(u32),
    Return,
    Exit,
}

#[derive(Debug, Clone)]
pub struct Function {
    pub def: Arc<FunctionDef>,
    pub source: Arc<str>,
}

impl Function {
    pub fn text(&self) -> &str {
        self.def.span.slice(&self.source)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Options {
    pub errexit: bool,
    pub pipefail: bool,
    pub noglob: bool,
    pub nullglob: bool,
    pub nounset: bool,
    pub unbound_status: i32,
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
    pub vars: VarsSnapshot,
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

#[derive(Debug)]
pub struct TxRecord {
    pub id: String,
    pub command: String,
    pub preimages: Vec<(PathBuf, Preimage)>,
    pub opaque_after: Option<String>,
    index: HashMap<PathBuf, usize>,
    copied_bytes: u64,
}

impl TxRecord {
    fn new(id: String, command: String) -> Self {
        Self {
            id,
            command,
            preimages: Vec::new(),
            opaque_after: None,
            index: HashMap::new(),
            copied_bytes: 0,
        }
    }

    /// Returns whether the path was captured just now and whether it is a directory worth descending into.
    fn capture(&mut self, store: &mut UndoStore, path: &Path) -> Result<(bool, bool), String> {
        let meta = stat_for_capture(path)?;
        if let Some(&idx) = self.index.get(path) {
            let was_dir = matches!(self.preimages[idx].1, Preimage::Dir { .. });
            return Ok((false, was_dir && meta.is_some_and(|m| m.is_dir())));
        }
        if self.preimages.len() >= TX_CAPTURE_MAX_ENTRIES {
            return Err(CAPTURE_LIMIT.to_string());
        }
        let budget = TX_CAPTURE_MAX_COPY_BYTES.saturating_sub(self.copied_bytes);
        let pre = save_state(store, path, meta.as_ref(), budget)?;
        let is_dir = matches!(pre, Preimage::Dir { .. });
        self.copied_bytes += pre.copied_bytes();
        self.index.insert(path.to_path_buf(), self.preimages.len());
        self.preimages.push((path.to_path_buf(), pre));
        Ok((true, is_dir))
    }
}

fn walk(
    roots: Vec<PathBuf>,
    mut visit: impl FnMut(&Path) -> Result<bool, String>,
) -> Result<(), String> {
    let mut pending = roots;
    while let Some(path) = pending.pop() {
        if visit(&path)? {
            let unreadable = |e: std::io::Error| format!("cannot read {}: {e}", path.display());
            for entry in std::fs::read_dir(&path).map_err(unreadable)? {
                pending.push(entry.map_err(unreadable)?.path());
            }
        }
    }
    Ok(())
}

#[derive(Debug)]
struct RedoRecord {
    txs: Vec<TxRecord>,
    replaced: Vec<(PathBuf, Preimage)>,
}

pub struct Session {
    pub cwd: PathBuf,
    pub vars: Vars,
    pub fds: Fds,
    pub functions: Arc<BTreeMap<Name, Function>>,
    pub traps: BTreeMap<String, String>,
    pub last_status: i32,
    pub interactive: bool,
    pub shell_pgid: Pid,
    pub saved_termios: Mutex<Option<Termios>>,
    pub tty: Option<OwnedFd>,
    pub jobs: Vec<Job>,
    pub finished_jobs: Vec<(usize, Pid, i32)>,
    pub next_job_id: usize,
    pub(crate) exit_request: Option<i32>,
    pub(crate) flow: Flow,
    pub(crate) condition_depth: u32,
    pub(crate) calls: u32,
    pub(crate) loops: u32,
    pub owns_process: bool,
    pub mutated_files: Vec<String>,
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
    pub dir_stack: Vec<PathBuf>,
    pub errexit: bool,
    pub pipefail: bool,
    pub noglob: bool,
    pub nullglob: bool,
    pub nounset: bool,
    pub unbound_status: i32,
}

impl Session {
    fn blank(cwd: PathBuf, vars: Vars) -> Self {
        let uid = next_session_uid();
        Self {
            undo_store: UndoStore::new(cwd.clone(), format!("{}-{uid}", std::process::id())),
            cwd,
            vars,
            fds: Fds::default(),
            functions: Arc::default(),
            traps: BTreeMap::new(),
            last_status: 0,
            interactive: false,
            shell_pgid: getpgrp(),
            saved_termios: Mutex::new(None),
            tty: None,
            jobs: Vec::new(),
            finished_jobs: Vec::new(),
            next_job_id: 1,
            exit_request: None,
            flow: Flow::Next,
            condition_depth: 0,
            calls: 0,
            loops: 0,
            owns_process: false,
            mutated_files: Vec::new(),
            tx_log: Vec::new(),
            redo_log: Vec::new(),
            opaque_floor: None,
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
            dir_stack: Vec::new(),
            errexit: false,
            pipefail: false,
            noglob: false,
            nullglob: false,
            nounset: false,
            unbound_status: 1,
        }
    }

    pub fn new(interactive: bool) -> Result<Self, StructuredDiagnostic> {
        let cwd = std::env::current_dir()
            .map_err(|e| StructuredDiagnostic::from_io("E_GETCWD", &e, None))?;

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

            for sig in [
                Signal::SIGINT,
                Signal::SIGQUIT,
                Signal::SIGTSTP,
                Signal::SIGTTIN,
                Signal::SIGTTOU,
            ] {
                let _ = unsafe { signal(sig, SigHandler::SigIgn) };
            }

            let my_pid = nix::unistd::getpid();
            if shell_pgid != my_pid {
                let _ = setpgid(my_pid, my_pid);
                shell_pgid = my_pid;
            }
            let _ = tcsetpgrp(&stdin, shell_pgid);
            saved_termios = tcgetattr(&stdin).ok();
        }

        Ok(Self {
            interactive: interactive_tty,
            shell_pgid,
            saved_termios: Mutex::new(saved_termios),
            tty,
            ..Self::blank(cwd, Vars::from_process_env())
        })
    }

    pub fn options(&self) -> Options {
        Options {
            errexit: self.errexit,
            pipefail: self.pipefail,
            noglob: self.noglob,
            nullglob: self.nullglob,
            nounset: self.nounset,
            unbound_status: self.unbound_status,
        }
    }

    pub fn set_options(&mut self, options: Options) {
        self.errexit = options.errexit;
        self.pipefail = options.pipefail;
        self.noglob = options.noglob;
        self.nullglob = options.nullglob;
        self.nounset = options.nounset;
        self.unbound_status = options.unbound_status;
    }

    pub fn request_exit(&mut self, status: i32) {
        self.exit_request = Some(status);
    }

    pub fn exit_requested(&self) -> Option<i32> {
        self.exit_request
    }

    pub fn clear_exit(&mut self) {
        self.exit_request = None;
    }

    pub fn request_flow(&mut self, flow: Flow) {
        self.flow = flow;
    }

    pub fn take_flow(&mut self) -> Flow {
        std::mem::take(&mut self.flow)
    }

    pub fn in_condition(&self) -> bool {
        self.condition_depth > 0
    }

    pub fn errexit_active(&self) -> bool {
        self.errexit && !self.in_condition()
    }

    pub fn begin_condition(&mut self) {
        self.condition_depth += 1;
    }

    pub fn end_condition(&mut self) {
        self.condition_depth = self.condition_depth.saturating_sub(1);
    }

    pub fn call_depth(&self) -> u32 {
        self.calls
    }

    pub fn begin_call(&mut self) {
        self.calls += 1;
    }

    pub fn end_call(&mut self) {
        self.calls = self.calls.saturating_sub(1);
    }

    pub fn loop_depth(&self) -> u32 {
        self.loops
    }

    pub fn begin_loop(&mut self) {
        self.loops += 1;
    }

    pub fn end_loop(&mut self) {
        self.loops = self.loops.saturating_sub(1);
    }

    pub fn define_function(&mut self, name: Name, function: Function) {
        Arc::make_mut(&mut self.functions).insert(name, function);
    }

    pub fn function(&self, name: &str) -> Option<&Function> {
        if self.functions.is_empty() {
            return None;
        }
        self.functions.get(&Name::parse(name)?)
    }

    pub fn report(&mut self, diag: StructuredDiagnostic) {
        self.reports.push(diag);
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
        let mut child = Self {
            functions: Arc::clone(&self.functions),
            traps: self.traps.clone(),
            last_status: self.last_status,
            shell_pgid: self.shell_pgid,
            next_tx_id: self.next_tx_id,
            taint: self.taint,
            idle_ttl: Duration::from_secs(300),
            ephemeral: true,
            aliases: self.aliases.clone(),
            dir_stack: self.dir_stack.clone(),
            ..Self::blank(self.cwd.clone(), self.vars.clone())
        };
        child.set_options(self.options());
        child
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
            vars: self.vars.snapshot(),
            last_status: self.last_status,
            mutated_files: self.mutated_files.clone(),
        };
        serde_json::to_string(&snap)
            .map_err(|e| StructuredDiagnostic::new("E_SNAPSHOT", e.to_string(), None, None))
    }

    pub fn restore(json: &str) -> Result<Self, StructuredDiagnostic> {
        let snap: SessionSnapshot = serde_json::from_str(json)
            .map_err(|e| StructuredDiagnostic::new("E_RESTORE", e.to_string(), None, None))?;
        Ok(Self {
            last_status: snap.last_status,
            mutated_files: snap.mutated_files,
            ..Self::blank(snap.cwd, Vars::from_snapshot(snap.vars))
        })
    }

    pub fn begin_tx(&mut self, command: impl Into<String>) -> String {
        self.finish_tx();
        if self.tx_log.len() >= LEDGER_MAX_RECORDS {
            self.tx_log.remove(0);
        }
        let id = format!("tx_{:03}", self.next_tx_id);
        self.next_tx_id += 1;
        self.tx_log.push(TxRecord::new(id.clone(), command.into()));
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
        match walk(vec![path.to_path_buf()], |next| self.capture_one(next)) {
            Ok(()) => true,
            Err(reason) => {
                self.mark_capture_failed(&reason);
                false
            }
        }
    }

    fn capture_one(&mut self, path: &Path) -> Result<bool, String> {
        let Some(tx) = self.tx_log.last_mut() else {
            return Ok(false);
        };
        let (fresh, descend) = tx.capture(&mut self.undo_store, path)?;
        if fresh {
            self.redo_log.clear();
            self.opaque_floor = None;
        }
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
        self.mark_opaque(format!("{command}: {reason}"));
    }

    pub fn mark_opaque(&mut self, what: String) {
        self.redo_log.clear();
        match self.tx_log.last_mut() {
            Some(tx) => {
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
            && let Some(what) = empty.opaque_after
        {
            self.mark_opaque(what);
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
        let drained: Vec<TxRecord> = self.tx_log.drain(pos..).collect();
        // Rollback does not undo what an external did after these records, so the marker keeps guarding the new top.
        if let Some(what) = drained.iter().rev().find_map(|t| t.opaque_after.clone()) {
            self.mark_opaque(what);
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
        let mut saved = TxRecord::new(String::new(), String::new());
        // Restoring an absent path deletes whatever is there, including a whole tree. Those roots
        // go first so a plain visit of the same path from another record cannot hide its children.
        let mut roots: Vec<(&PathBuf, bool)> = txs
            .iter()
            .flat_map(|t| &t.preimages)
            .map(|(path, pre)| (path, matches!(pre, Preimage::Absent)))
            .collect();
        roots.sort_by_key(|&(_, descend)| !descend);
        for (root, descend) in roots {
            walk(vec![root.clone()], |path| {
                let (fresh, is_dir) = saved.capture(&mut self.undo_store, path)?;
                Ok(fresh && is_dir && descend)
            })
            .ok()?;
        }
        Some(saved.preimages)
    }

    pub fn redo_last(&mut self) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.finish_tx();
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
        self.finish_tx();
        let opaque =
            |message: String| StructuredDiagnostic::new("E_TX_OPAQUE", message, None, None);
        let Some(last) = self.tx_log.last() else {
            return match &self.opaque_floor {
                Some(cmd) => Err(opaque(format!(
                    "\"{cmd}\" ran and is not undoable; nothing is recorded before it"
                ))),
                None => Ok(None),
            };
        };
        if let Some(cmd) = &last.opaque_after {
            let id = &last.id;
            return Err(opaque(format!(
                "\"{cmd}\" ran after {id} and is not undoable; run \"rollback {id}\" to revert {id} anyway"
            )));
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
        let own = nix::unistd::getpgrp();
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
