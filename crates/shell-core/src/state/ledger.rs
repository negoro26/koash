use std::collections::HashMap;
use std::os::unix::fs::FileTypeExt;
use std::path::{Path, PathBuf};

use crate::value::{Code, StructuredDiagnostic};

use crate::policy::confine::{Gate, fd_path};
use crate::state::cwd::open_dir;
use crate::state::postimage::{Fingerprint, Postimages};
use crate::state::swap::{Failed, Preimage, behind_link, children, save, swap};
use crate::state::undo_store::UndoStore;

pub(crate) fn tx_error(code: Code, message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

fn push_capped<T>(log: &mut Vec<T>, item: T) {
    if log.len() >= LEDGER_MAX_RECORDS {
        log.remove(0);
    }
    log.push(item);
}

/// The failure of a step, or of the whole run of them, with what had been given up by then.
fn report(mut e: StructuredDiagnostic, lost: &[String]) -> StructuredDiagnostic {
    if !lost.is_empty() {
        e.message = format!("{}; cannot bring back {}", e.message, lost.join(", "));
    }
    e
}

fn cannot_restore(lost: &[String]) -> Result<(), StructuredDiagnostic> {
    if lost.is_empty() {
        return Ok(());
    }
    let e = tx_error(Code::Rollback, "everything else is restored".to_string());
    Err(report(e, lost))
}

pub(crate) const TX_CAPTURE_MAX_COPY_BYTES: u64 = 64 * 1024 * 1024;
pub(crate) const TX_CAPTURE_MAX_ENTRIES: usize = 10_000;
const LEDGER_MAX_RECORDS: usize = 50;

#[derive(Debug, Default)]
pub struct TxRecord {
    pub id: String,
    pub command: String,
    /// Each path with what [`swap`] makes of it, oldest first. No saved path goes through a link:
    /// each names the one place it had when it was saved.
    pub preimages: Vec<(PathBuf, Preimage)>,
    pub opaque_after: Option<String>,
    pub(crate) postimages: Postimages,
    index: HashMap<PathBuf, usize>,
    copied_bytes: u64,
    known_postimages: HashMap<PathBuf, Fingerprint>,
    /// The first path past the entry limit; it and what follows were not saved.
    pub(crate) overflow: Option<PathBuf>,
    /// The directory the command named last and where that is, until something may move.
    parent: Option<(PathBuf, PathBuf)>,
}

/// Where `dir` is, following every link, also when its last components do not exist. The kernel
/// walks the path once; `canonicalize` would ask about each component on its own.
fn resolve(dir: &Path) -> Option<PathBuf> {
    open_dir(dir)
        .and_then(|dir| fd_path(&dir))
        .or_else(|| Some(resolve(dir.parent()?)?.join(dir.file_name()?)))
}

/// What saving one path did; `walk`: it is a directory whose contents are to be saved too.
enum Captured {
    New {
        walk: bool,
    },
    /// Saved before, made by this command, or past the limit.
    Skipped {
        walk: bool,
    },
}

impl TxRecord {
    fn new(id: String, command: String) -> Self {
        Self {
            id,
            command,
            ..Self::default()
        }
    }

    /// An empty record that takes this one's place on the other stack.
    pub(crate) fn successor(&self, id: String, command: String) -> Self {
        Self {
            opaque_after: self.opaque_after.clone(),
            overflow: self.overflow.clone(),
            ..Self::new(id, command)
        }
    }

    pub(crate) fn saved(&self, path: &Path) -> Option<&Preimage> {
        self.index.get(path).map(|&i| &self.preimages[i].1)
    }

    /// `path` with every link above its last component followed.
    fn real(&mut self, path: PathBuf) -> PathBuf {
        let (Some(dir), Some(name)) = (path.parent(), path.file_name()) else {
            return path;
        };
        if self.parent.as_ref().is_none_or(|(named, _)| named != dir) {
            self.parent = resolve(dir).map(|real| (dir.to_path_buf(), real));
        }
        match &self.parent {
            Some((_, real)) if real != dir => real.join(name),
            _ => path,
        }
    }

    /// The one check for changes made by others: `Err` names the paths that no longer hold what
    /// they did when the record was made, or nothing when that cannot be told.
    fn unchanged(&self) -> Result<(), Option<String>> {
        let Some(paths) = self.postimages.drifted(u64::MAX, TX_CAPTURE_MAX_ENTRIES) else {
            return Err(None);
        };
        // What a link now leads to is not what the record saved there; `swap` leaves it alone.
        let paths: Vec<_> = paths
            .iter()
            .filter(|path| !behind_link(path))
            .map(|path| path.display().to_string())
            .collect();
        if paths.is_empty() {
            Ok(())
        } else {
            Err(Some(paths.join(", ")))
        }
    }

    fn capture(&mut self, store: &mut UndoStore, path: &Path) -> Captured {
        if let Some(&idx) = self.index.get(path) {
            self.known_postimages.remove(path);
            let was_dir = matches!(self.preimages[idx].1, Preimage::Dir { .. });
            let is_dir = std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir());
            return Captured::Skipped {
                walk: was_dir && is_dir,
            };
        }
        // Under what was not a directory the command found nothing: what is there now, it made.
        let made = path.ancestors().skip(1).any(|above| {
            matches!(
                self.saved(above),
                Some(Preimage::Absent | Preimage::File { .. } | Preimage::Link { .. })
            )
        });
        if made {
            return Captured::Skipped { walk: false };
        }
        if self.preimages.len() >= TX_CAPTURE_MAX_ENTRIES {
            self.overflow.get_or_insert_with(|| path.to_path_buf());
            return Captured::Skipped { walk: false };
        }
        let budget = TX_CAPTURE_MAX_COPY_BYTES.saturating_sub(self.copied_bytes);
        let before = save(store, path, budget);
        let is_dir = matches!(before, Preimage::Dir { .. });
        self.copied_bytes += before.copied_bytes();
        if matches!(before, Preimage::Dir { .. } | Preimage::Link { .. }) {
            // It may be about to go, and with it where paths lead.
            self.parent = None;
        }
        self.push(path.to_path_buf(), before);
        self.postimages = Postimages::Pending;
        Captured::New { walk: is_dir }
    }

    pub(crate) fn push(&mut self, path: PathBuf, preimage: Preimage) {
        self.index.insert(path.clone(), self.preimages.len());
        self.preimages.push((path, preimage));
    }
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
    redo: Vec<Vec<TxRecord>>,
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

    /// Saves a path that is about to be written through: a link and what it leads to.
    pub(crate) fn record_preimage(&mut self, path: &Path) {
        let mut next = path.to_path_buf();
        // The kernel gives up on a chain of 40 links, so the write fails there too.
        for _ in 0..40 {
            next = self.real_name(next);
            self.capture_one(&next);
            match std::fs::read_link(&next) {
                Ok(target) => next = next.parent().map_or(target.clone(), |p| p.join(&target)),
                Err(_) => break,
            }
        }
    }

    pub(crate) fn record_postimage_hash(&mut self, path: &Path, len: u64, mode: u32, hash: u64) {
        if let Some(tx) = self.log.last_mut() {
            tx.known_postimages
                .insert(path.to_path_buf(), Fingerprint::File { len, mode, hash });
        }
    }

    fn real_name(&mut self, path: PathBuf) -> PathBuf {
        self.materialize();
        match self.log.last_mut() {
            Some(tx) => tx.real(path),
            None => path,
        }
    }

    /// Saves what `mv src dest` is about to change: both trees, and when `dest` was a directory
    /// before the command, the names that the new one brings under it.
    pub(crate) fn record_move(&mut self, src: &Path, dest: &Path) {
        self.record_tree(src);
        self.record_tree(dest);
        let (src, dest) = (
            self.real_name(src.to_path_buf()),
            self.real_name(dest.to_path_buf()),
        );
        let was = self.log.last().and_then(|tx| tx.saved(&dest));
        if !matches!(was, Some(Preimage::Dir { .. })) {
            return;
        }
        let mut pending = vec![src.clone()];
        while let Some(path) = pending.pop() {
            if let Ok(below) = path.strip_prefix(&src)
                && !below.as_os_str().is_empty()
            {
                self.capture_one(&dest.join(below));
            }
            if path.symlink_metadata().is_ok_and(|m| m.is_dir()) {
                pending.extend(children(&path).unwrap_or_default());
            }
        }
    }

    /// Saves a path that is about to be removed or renamed, with all that is under it.
    pub(crate) fn record_tree(&mut self, path: &Path) {
        // Only the top can be named through a link: the walk follows none.
        let mut pending = vec![self.real_name(path.to_path_buf())];
        while let Some(path) = pending.pop() {
            if !self.capture_one(&path) {
                continue;
            }
            match children(&path) {
                Ok(found) => pending.extend(found),
                Err(e) => {
                    if let Some(tx) = self.log.last_mut()
                        && let Some(&idx) = tx.index.get(&path)
                    {
                        tx.preimages[idx].1 = Preimage::Lost(e.to_string());
                    }
                }
            }
        }
    }

    pub(crate) fn record_output_target(&mut self, path: &Path) {
        let stateless = std::fs::metadata(path).is_ok_and(|m| {
            let kind = m.file_type();
            kind.is_char_device() || kind.is_fifo()
        });
        if !stateless {
            self.record_preimage(path);
        }
    }

    /// Whether there is a directory to walk into.
    fn capture_one(&mut self, path: &Path) -> bool {
        self.materialize();
        let Some(tx) = self.log.last_mut() else {
            return false;
        };
        match tx.capture(&mut self.store, path) {
            Captured::Skipped { walk } => walk,
            Captured::New { walk } => {
                self.redo.clear();
                self.floor = None;
                walk
            }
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
        if let Some(tx) = self.log.last_mut() {
            tx.parent = None;
        }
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
        force: bool,
    ) -> Result<usize, StructuredDiagnostic> {
        let pos = self.log.iter().position(|t| t.id == tx_id).ok_or_else(|| {
            tx_error(Code::TxNotFound, format!("transaction `{tx_id}` not found"))
        })?;
        // One entry after the other: a record leaves the log once all its files are back.
        let (mut undone, mut lost) = (Vec::new(), Vec::new());
        let mut failed = None;
        while self.log.len() > pos && failed.is_none() {
            let Some(tx) = self.log.pop() else { break };
            match swap(&mut self.store, gate, &tx, force) {
                Ok((inverse, gone)) => {
                    lost.extend(gone);
                    undone.push(inverse);
                }
                Err(e) => {
                    self.log.push(tx);
                    failed = Some(e);
                }
            }
        }
        undone.reverse();
        let restored = undone.iter().map(|t| t.preimages.len()).sum();
        let ids: Vec<_> = undone.iter().map(|t| t.id.as_str()).collect();
        let ids = ids.join(", ");
        if !undone.is_empty() {
            self.keep_opaque_guard(&undone);
            push_capped(&mut self.redo, undone);
        }
        match failed {
            Some(failed) => {
                let mut e = self.keep_left(failed);
                let stayed = self.log.iter().rev().find(|t| !t.id.ends_with("_left"));
                if let Some(stayed) = stayed {
                    e.message = format!("{}; {} stayed", e.message, stayed.id);
                }
                if !ids.is_empty() {
                    e.message = format!("{}; already undone and in redo: {ids}", e.message);
                }
                Err(report(e, &lost))
            }
            None => cannot_restore(&lost).map(|()| restored),
        }
    }

    /// What a failed swap could not put back stays on the log, where "undo -f" reaches it.
    fn keep_left(&mut self, failed: Failed) -> StructuredDiagnostic {
        if let Some(left) = failed.left {
            push_capped(&mut self.log, *left);
        }
        failed.error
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
        force: bool,
    ) -> Result<Option<(String, usize)>, StructuredDiagnostic> {
        self.close();
        let Some(group) = self.redo.last() else {
            return Ok(None);
        };
        let first = group.first().map(|t| t.id.clone()).unwrap_or_default();
        let (mut restored, mut lost) = (0, Vec::new());
        // What is redone moves to the log at once, so a failure leaves the rest to be repeated.
        while let Some(tx) = self.redo.last().and_then(|group| group.first()) {
            if !force && let Err(paths) = tx.unchanged() {
                let what = paths.map_or_else(
                    || "cannot tell whether files changed".to_string(),
                    |paths| format!("{paths} changed"),
                );
                let message = format!(
                    "{what} since the undo; {} is left as it was; -f overwrites it",
                    tx.id
                );
                return Err(report(tx_error(Code::TxOpaque, message), &lost));
            }
            match swap(&mut self.store, gate, tx, force) {
                Ok((inverse, gone)) => {
                    lost.extend(gone);
                    restored += inverse.preimages.len();
                    push_capped(&mut self.log, inverse);
                    if let Some(group) = self.redo.last_mut() {
                        group.remove(0);
                    }
                }
                Err(e) => return Err(report(self.keep_left(e), &lost)),
            }
        }
        self.redo.pop();
        cannot_restore(&lost)?;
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
            && let Err(paths) = last.unchanged()
        {
            let id = &last.id;
            return Err(opaque(match paths {
                Some(paths) => format!(
                    "\"{cmd}\" modified {paths} after {id}; run \"undo --force\" or \"rollback {id}\" to overwrite external changes"
                ),
                None => format!(
                    "\"{cmd}\" ran after {id} and is not undoable; run \"undo --force\" or \"rollback {id}\" to revert {id} anyway"
                ),
            }));
        }
        let last = last.id.clone();
        let count = self.rollback(gate, &last, force)?;
        Ok(Some((last, count)))
    }
}
