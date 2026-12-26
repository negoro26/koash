use std::collections::HashMap;
use std::fs::Permissions;
use std::io;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;

use crate::value::{Code, StructuredDiagnostic};

use crate::policy::confine::{Gate, Removal};
use crate::state::postimage::{Fingerprint, Postimages};
use crate::state::undo_store::{Snapshot, SnapshotError, UndoStore};

fn rollback_error(e: io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::Rollback, &e, None)
}

fn tx_error(code: Code, message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn push_capped<T>(log: &mut Vec<T>, item: T) {
    if log.len() >= LEDGER_MAX_RECORDS {
        log.remove(0);
    }
    log.push(item);
}

const CAPTURE_LIMIT: &str = "capture limit exceeded";

fn stat_for_capture(path: &Path) -> Result<Option<std::fs::Metadata>, String> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) => Ok(Some(meta)),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(None),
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
    match store.snapshot(path, copy_budget) {
        Ok(snapshot) => Ok(Preimage::File { snapshot, mode }),
        Err(SnapshotError::OverBudget) => Err(CAPTURE_LIMIT.to_string()),
        Err(SnapshotError::Io(e)) => Err(format!("cannot snapshot {}: {e}", path.display())),
    }
}

fn save_replaced(store: &mut UndoStore, txs: &[TxRecord]) -> Option<Vec<(PathBuf, Preimage)>> {
    store.begin_entry();
    let mut saved = TxRecord::new(String::new(), String::new());
    for (root, descend) in absent_paths_first(txs) {
        walk(vec![root.clone()], |path| {
            let outcome = saved.capture(store, path)?;
            Ok(outcome.fresh && outcome.descend && descend)
        })
        .ok()?;
    }
    Some(saved.preimages)
}

fn restore_state(gate: &Gate, path: &Path, state: &Preimage) -> Result<(), StructuredDiagnostic> {
    let place = gate.at(path)?;
    match state {
        Preimage::File { snapshot, mode } => {
            if let Some(parent) = place.parent() {
                let _ = parent.mkdir_all(0o777);
            }
            let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC;
            let mut file = place.open(flags, *mode).map_err(rollback_error)?;
            snapshot.restore(&mut file).map_err(rollback_error)?;
            file.set_permissions(Permissions::from_mode(*mode))
                .map_err(rollback_error)
        }
        Preimage::Dir { mode } => {
            place.mkdir_all(*mode).map_err(rollback_error)?;
            place.chmod(*mode).map_err(rollback_error)
        }
        Preimage::Absent => {
            let removed = match place.metadata(false) {
                Ok(meta) if meta.is_dir() => {
                    let mut failed = None;
                    place.remove_tree(path, &mut |event| {
                        if let Removal::Failed { error, .. } = event {
                            failed.get_or_insert(error);
                        }
                    });
                    failed.map_or(Ok(()), Err)
                }
                Ok(_) => place.unlink(),
                Err(e) => Err(e),
            };
            match removed {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(rollback_error(e)),
                _ => Ok(()),
            }
        }
    }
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

pub(crate) const TX_CAPTURE_MAX_COPY_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const TX_CAPTURE_MAX_ENTRIES: usize = 10_000;
const LEDGER_MAX_RECORDS: usize = 50;

#[derive(Debug, Default)]
pub struct TxRecord {
    pub id: String,
    pub command: String,
    pub preimages: Vec<(PathBuf, Preimage)>,
    pub opaque_after: Option<String>,
    postimages: Postimages,
    index: HashMap<PathBuf, usize>,
    copied_bytes: u64,
    known_postimages: HashMap<PathBuf, Fingerprint>,
}

struct CaptureOutcome {
    fresh: bool,
    descend: bool,
}

impl TxRecord {
    fn new(id: String, command: String) -> Self {
        Self {
            id,
            command,
            ..Self::default()
        }
    }

    fn capture(&mut self, store: &mut UndoStore, path: &Path) -> Result<CaptureOutcome, String> {
        let meta = stat_for_capture(path)?;
        if let Some(&idx) = self.index.get(path) {
            self.known_postimages.remove(path);
            let was_dir = matches!(self.preimages[idx].1, Preimage::Dir { .. });
            return Ok(CaptureOutcome {
                fresh: false,
                descend: was_dir && meta.is_some_and(|m| m.is_dir()),
            });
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
        self.postimages = Postimages::Pending;
        Ok(CaptureOutcome {
            fresh: true,
            descend: is_dir,
        })
    }
}

fn absent_paths_first(txs: &[TxRecord]) -> Vec<(&PathBuf, bool)> {
    let mut roots: Vec<(&PathBuf, bool)> = txs
        .iter()
        .flat_map(|t| &t.preimages)
        .map(|(path, pre)| (path, matches!(pre, Preimage::Absent)))
        .collect();
    roots.sort_by_key(|&(_, absent)| !absent);
    roots
}

fn walk(
    roots: Vec<PathBuf>,
    mut visit: impl FnMut(&Path) -> Result<bool, String>,
) -> Result<(), String> {
    let mut pending = roots;
    while let Some(path) = pending.pop() {
        if visit(&path)? {
            let unreadable = |e: io::Error| format!("cannot read {}: {e}", path.display());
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

enum Tx {
    Idle,
    Open {
        command: String,
        opaque: Option<String>,
    },
    Active,
}

pub struct Ledger {
    log: Vec<TxRecord>,
    redo: Vec<RedoRecord>,
    floor: Option<String>,
    store: UndoStore,
    pub(crate) next_id: usize,
    tx: Tx,
    spare: String,
    pub(crate) scope: u32,
}

impl Ledger {
    pub(crate) fn new() -> Self {
        Self {
            log: Vec::new(),
            redo: Vec::new(),
            floor: None,
            store: UndoStore::default(),
            next_id: 1,
            tx: Tx::Idle,
            spare: String::new(),
            scope: 0,
        }
    }

    pub fn log(&self) -> &[TxRecord] {
        &self.log
    }

    pub fn redo_depth(&self) -> usize {
        self.redo.len()
    }

    pub(crate) fn begin(&mut self, command: &str) {
        if self.scope == 0 {
            self.close();
            let mut buffer = std::mem::take(&mut self.spare);
            buffer.clear();
            buffer.push_str(command);
            self.tx = Tx::Open {
                command: buffer,
                opaque: None,
            };
        }
    }

    pub(crate) fn finish(&mut self) {
        if self.scope == 0 {
            self.close();
        }
    }

    fn materialize(&mut self) {
        self.tx = match std::mem::replace(&mut self.tx, Tx::Idle) {
            Tx::Open { command, opaque } => {
                let id = format!("tx_{:03}", self.next_id);
                self.next_id += 1;
                self.store.begin_entry();
                let mut record = TxRecord::new(id, command);
                record.opaque_after = opaque;
                push_capped(&mut self.log, record);
                Tx::Active
            }
            Tx::Idle if self.log.is_empty() => Tx::Idle,
            Tx::Idle | Tx::Active => Tx::Active,
        };
    }

    pub(crate) fn record_preimage(&mut self, path: &Path) -> bool {
        let captured = self.capture_one(path).map(drop);
        self.captured(captured)
    }

    pub(crate) fn record_postimage_hash(&mut self, path: &Path, len: u64, mode: u32, hash: u64) {
        if let Some(tx) = self.log.last_mut() {
            tx.known_postimages
                .insert(path.to_path_buf(), Fingerprint::File { len, mode, hash });
        }
    }

    pub(crate) fn record_tree(&mut self, path: &Path) -> bool {
        let captured = walk(vec![path.to_path_buf()], |next| self.capture_one(next));
        self.captured(captured)
    }

    pub(crate) fn record_output_target(&mut self, path: &Path) -> bool {
        let stateless = std::fs::metadata(path).is_ok_and(|m| {
            let kind = m.file_type();
            kind.is_char_device() || kind.is_fifo()
        });
        stateless || self.record_preimage(path)
    }

    fn captured(&mut self, result: Result<(), String>) -> bool {
        result
            .inspect_err(|reason| self.mark_capture_failed(reason))
            .is_ok()
    }

    fn capture_one(&mut self, path: &Path) -> Result<bool, String> {
        self.materialize();
        let Some(tx) = self.log.last_mut() else {
            return Ok(false);
        };
        let outcome = tx.capture(&mut self.store, path)?;
        if outcome.fresh {
            self.redo.clear();
            self.floor = None;
        }
        Ok(outcome.descend)
    }

    fn mark_capture_failed(&mut self, reason: &str) {
        let command = self.log.last().map_or("", |t| &t.command);
        let what = format!("{command}: {reason}");
        self.mark_opaque(what);
        if let Some(tx) = self.log.last_mut() {
            tx.postimages = Postimages::Unverifiable;
        }
    }

    fn carry_opaque(&mut self, what: String, unverifiable: bool) {
        self.mark_opaque(what);
        if unverifiable && let Some(top) = self.log.last_mut() {
            top.postimages = Postimages::Unverifiable;
        }
    }

    pub(crate) fn mark_opaque(&mut self, what: String) {
        self.redo.clear();
        let slot = match (&mut self.tx, self.log.last_mut()) {
            (Tx::Open { opaque, .. }, _) => opaque,
            (_, Some(tx)) => &mut tx.opaque_after,
            (_, None) => &mut self.floor,
        };
        slot.get_or_insert(what);
    }

    fn close(&mut self) {
        match std::mem::replace(&mut self.tx, Tx::Idle) {
            Tx::Idle => {}
            Tx::Open { command, opaque } => {
                self.spare = command;
                if let Some(what) = opaque {
                    self.mark_opaque(what);
                }
            }
            Tx::Active => {
                if self.log.last().is_some_and(|t| t.preimages.is_empty())
                    && let Some(empty) = self.log.pop()
                {
                    self.next_id -= 1;
                    if let Some(what) = empty.opaque_after {
                        self.carry_opaque(what, empty.postimages.is_unverifiable());
                    }
                } else if let Some(tx) = self.log.last_mut()
                    && tx.opaque_after.is_none()
                    && tx.postimages.is_pending()
                {
                    tx.postimages = Postimages::capture(
                        tx.preimages.iter().map(|(path, _)| path.as_path()),
                        &tx.known_postimages,
                        TX_CAPTURE_MAX_COPY_BYTES,
                        TX_CAPTURE_MAX_ENTRIES,
                    );
                }
            }
        }
    }

    pub(crate) fn rollback(
        &mut self,
        gate: &Gate,
        tx_id: &str,
    ) -> Result<usize, StructuredDiagnostic> {
        let pos = self.log.iter().position(|t| t.id == tx_id).ok_or_else(|| {
            tx_error(Code::TxNotFound, format!("transaction `{tx_id}` not found"))
        })?;
        for (path, _) in self.log[pos..]
            .iter()
            .rev()
            .flat_map(|t| t.preimages.iter().rev())
        {
            gate.at(path)?;
        }
        let undone = &self.log[pos..];
        let replaced = save_replaced(&mut self.store, undone);
        let restored = undone.iter().map(|t| t.preimages.len()).sum();
        // The records hold the only copy of the old contents: they stay until every file is
        // back, so that a rollback that failed half way can be repeated.
        for (path, pre) in undone.iter().rev().flat_map(|t| t.preimages.iter().rev()) {
            restore_state(gate, path, pre)?;
        }
        let drained: Vec<TxRecord> = self.log.drain(pos..).collect();
        self.keep_opaque_guard(&drained);
        if let Some(replaced) = replaced {
            let record = RedoRecord {
                txs: drained,
                replaced,
            };
            push_capped(&mut self.redo, record);
        }
        Ok(restored)
    }

    fn keep_opaque_guard(&mut self, drained: &[TxRecord]) {
        if let Some(marked) = drained.iter().rev().find(|t| t.opaque_after.is_some()) {
            let what = marked.opaque_after.clone().unwrap_or_default();
            self.carry_opaque(what, marked.postimages.is_unverifiable());
        }
    }

    pub(crate) fn redo_last(
        &mut self,
        gate: &Gate,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.close();
        let Some(record) = self.redo.last() else {
            return Ok(None);
        };
        for (path, _) in record.replaced.iter().rev() {
            gate.at(path)?;
        }
        for (path, state) in record.replaced.iter().rev() {
            restore_state(gate, path, state)?;
        }
        let Some(record) = self.redo.pop() else {
            return Ok(None);
        };
        let restored = record.replaced.len();
        let first = record.txs.first().map(|t| t.id.clone()).unwrap_or_default();
        self.log.extend(record.txs);
        if self.log.len() > LEDGER_MAX_RECORDS {
            self.log.drain(..self.log.len() - LEDGER_MAX_RECORDS);
        }
        Ok(Some((first, restored)))
    }

    pub(crate) fn undo_last(
        &mut self,
        gate: &Gate,
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.close();
        let opaque = |message: String| tx_error(Code::TxOpaque, message);
        let Some(last) = self.log.last() else {
            return self.floor.as_ref().map_or(Ok(None), |cmd| {
                Err(opaque(format!(
                    "\"{cmd}\" ran and is not undoable; nothing is recorded before it"
                )))
            });
        };
        if let Some(cmd) = &last.opaque_after
            && !force
        {
            let id = &last.id;
            let drifted = last
                .postimages
                .drifted(TX_CAPTURE_MAX_COPY_BYTES, TX_CAPTURE_MAX_ENTRIES);
            match drifted.as_deref() {
                Some([]) => {}
                Some(paths) => {
                    let paths: Vec<_> = paths.iter().map(|p| p.display().to_string()).collect();
                    return Err(opaque(format!(
                        "\"{cmd}\" modified {} after {id}; run \"undo --force\" or \"rollback {id}\" to overwrite external changes",
                        paths.join(", ")
                    )));
                }
                None => {
                    return Err(opaque(format!(
                        "\"{cmd}\" ran after {id} and is not undoable; run \"undo --force\" or \"rollback {id}\" to revert {id} anyway"
                    )));
                }
            }
        }
        let last = last.id.clone();
        let count = self.rollback(gate, &last)?;
        Ok(Some((last, count)))
    }
}
