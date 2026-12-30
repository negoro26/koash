//! Exchanges what a record saved for what its paths hold now, completely or not at all. Undo,
//! redo and rollback are this one operation; its result is the record of the way back.

use std::cmp::Reverse;
use std::collections::{HashMap, HashSet};
use std::fs::{File, Metadata, Permissions};
use std::io;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{MetadataExt, PermissionsExt, fchown};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

use nix::fcntl::{OFlag, posix_fallocate};

use crate::policy::confine::{Gate, Place};
use crate::state::ledger::{TX_CAPTURE_MAX_COPY_BYTES, TX_CAPTURE_MAX_ENTRIES, TxRecord, tx_error};
use crate::state::postimage::Postimages;
use crate::state::undo_store::{Snapshot, SnapshotError, UndoStore};
use crate::sys::fs_util::{copy_xattrs, open_unfollowed};
use crate::value::{Code, StructuredDiagnostic};

/// What a path is to be made, or was found to be.
#[derive(Debug, Clone)]
pub enum Preimage {
    Absent,
    File {
        snapshot: Snapshot,
        mode: u32,
    },
    Dir {
        mode: u32,
    },
    Link {
        target: PathBuf,
    },
    /// Could not be saved, with the reason: it can be named, not brought back.
    Lost(String),
    /// A swap left the path alone. The swap back passes over it, the one after tries again.
    Skipped(Box<Preimage>),
}

impl Preimage {
    pub(crate) fn copied_bytes(&self) -> u64 {
        match self {
            Self::File { snapshot, .. } => snapshot.copied_bytes(),
            _ => 0,
        }
    }

    fn is_dir(&self) -> bool {
        matches!(self, Self::Dir { .. })
    }

    fn matches(&self, path: &Path) -> bool {
        let meta = std::fs::symlink_metadata(path);
        match (self, meta) {
            (Self::Absent, Err(e)) => absent(&e),
            (Self::Dir { mode }, Ok(meta)) => meta.is_dir() && meta.mode() & 0o7777 == *mode,
            (Self::Link { target }, Ok(_)) => std::fs::read_link(path).is_ok_and(|t| t == *target),
            (Self::File { snapshot, mode }, Ok(meta)) => {
                meta.is_file()
                    && meta.mode() & 0o7777 == *mode
                    && open_unfollowed(path).is_ok_and(|file| snapshot.same_as(&file))
            }
            _ => false,
        }
    }
}

fn absent(e: &io::Error) -> bool {
    matches!(
        e.kind(),
        io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
    )
}

/// What a path holds now. Never follows a link and never opens anything but a regular file.
pub(crate) fn save(store: &mut UndoStore, path: &Path, copy_budget: u64) -> Preimage {
    let lost = |why: &dyn std::fmt::Display| Preimage::Lost(why.to_string());
    let meta = match std::fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if absent(&e) => return Preimage::Absent,
        Err(e) => return lost(&e),
    };
    let mode = meta.mode() & 0o7777;
    if meta.is_dir() {
        Preimage::Dir { mode }
    } else if meta.is_symlink() {
        std::fs::read_link(path).map_or_else(|e| lost(&e), |target| Preimage::Link { target })
    } else if meta.is_file() {
        match store.snapshot(path, copy_budget) {
            Ok(snapshot) => Preimage::File { snapshot, mode },
            Err(SnapshotError::OverBudget) => lost(&"larger than the undo copy budget"),
            Err(SnapshotError::Io(e)) => lost(&e),
        }
    } else {
        lost(&"not a regular file, directory or link")
    }
}

pub(crate) fn children(dir: &Path) -> io::Result<Vec<PathBuf>> {
    std::fs::read_dir(dir)?
        .map(|entry| entry.map(|e| e.path()))
        .collect()
}

/// A swap that changed nothing. `left` records what could not be put back, if anything.
pub(crate) struct Failed {
    pub(crate) error: StructuredDiagnostic,
    pub(crate) left: Option<Box<TxRecord>>,
}

impl From<StructuredDiagnostic> for Failed {
    fn from(error: StructuredDiagnostic) -> Self {
        Self { error, left: None }
    }
}

struct Change {
    path: PathBuf,
    to: Preimage,
    from: Preimage,
    same: bool,
}

/// Everything the swap will do, with all it will replace already saved.
struct Plan<'a> {
    store: &'a mut UndoStore,
    gate: &'a Gate,
    record: &'a TxRecord,
    force: bool,
    budget: u64,
    seen: HashSet<PathBuf>,
    changes: Vec<Change>,
    /// Paths that are not to be touched, so neither are the directories above them.
    stays: Vec<PathBuf>,
    lost: Vec<String>,
    inverse: TxRecord,
}

impl Plan<'_> {
    fn leave(&mut self, path: PathBuf, to: Preimage) {
        self.inverse.push(path, Preimage::Skipped(Box::new(to)));
    }

    fn visit(&mut self, path: &Path) -> Result<(), StructuredDiagnostic> {
        if !self.seen.insert(path.to_path_buf()) {
            return Ok(());
        }
        let recorded = self.record.saved(path);
        // What the record does not speak of is under a directory that goes away.
        let mut to = match recorded {
            Some(Preimage::Skipped(_)) | None => Preimage::Absent,
            Some(to) => to.clone(),
        };
        self.gate.at(path)?;
        // Behind a link nothing on disk is the record's, and under what will not be a directory
        // nothing is to exist.
        let linked = self.record.behind_link(path);
        // `foreign`: a link over something no swap is going to replace, so another program's.
        let (mut gone, mut foreign) = (false, false);
        for above in path.ancestors().skip(1) {
            match self.record.saved(above) {
                Some(Preimage::Absent | Preimage::File { .. } | Preimage::Link { .. }) => {
                    gone = true;
                }
                Some(Preimage::Skipped(_) | Preimage::Lost(_)) => foreign |= above.is_symlink(),
                _ => {}
            }
        }
        if foreign && !matches!(to, Preimage::Absent) {
            self.lost
                .push(format!("{} (behind a link)", path.display()));
        }
        if foreign
            || linked && (gone || matches!(to, Preimage::Absent))
            || gone && std::fs::symlink_metadata(path).is_err()
        {
            if recorded.is_some() {
                self.leave(path.to_path_buf(), to);
            }
            return Ok(());
        }
        if gone {
            to = Preimage::Absent;
        }
        if let Preimage::Lost(why) = &to {
            self.lost.push(format!("{} ({why})", path.display()));
            if !linked && std::fs::symlink_metadata(path).is_ok() {
                self.stays.push(path.to_path_buf());
            }
            self.leave(path.to_path_buf(), to);
            return Ok(());
        }
        let mut same = false;
        let mut from = if linked {
            Preimage::Absent
        } else if to.matches(path) {
            same = true;
            to.clone()
        } else {
            save(self.store, path, self.budget)
        };
        let mut below = Vec::new();
        if from.is_dir() && !to.is_dir() {
            match children(path) {
                Ok(found) => below = found,
                Err(e) => from = Preimage::Lost(e.to_string()),
            }
        }
        if let Preimage::Lost(why) = &from {
            if !self.force {
                return Err(tx_error(
                    Code::Rollback,
                    format!(
                        "cannot keep {} for the way back ({why}); {} is left as it was; -f does the rest and leaves it there",
                        path.display(),
                        self.record.id
                    ),
                ));
            }
            self.lost.push(format!(
                "{}, which holds what cannot be saved ({why})",
                path.display()
            ));
            self.stays.push(path.to_path_buf());
            if recorded.is_some() {
                self.leave(path.to_path_buf(), to);
            }
            return Ok(());
        }
        if !same {
            self.budget = self.budget.saturating_sub(from.copied_bytes());
        }
        for child in below {
            self.visit(&child)?;
        }
        self.changes.push(Change {
            path: path.to_path_buf(),
            to,
            from,
            same,
        });
        Ok(())
    }

    /// Directories first, outermost first, so that what belongs inside has its place. The rest
    /// newest first: children leave a directory before it does, and two names of one file end with
    /// its oldest content.
    fn collect(&mut self) -> Result<(), StructuredDiagnostic> {
        let entries = &self.record.preimages;
        let mut dirs: Vec<_> = entries.iter().filter(|(_, to)| to.is_dir()).collect();
        dirs.sort_by_key(|(path, _)| path.components().count());
        let rest = entries
            .iter()
            .rev()
            .filter(|(_, to)| !matches!(to, Preimage::Dir { .. } | Preimage::Skipped(_)));
        for (path, _) in dirs.into_iter().chain(rest) {
            self.visit(path)?;
        }
        for (path, to) in entries {
            if let Preimage::Skipped(to) = to
                && !self.seen.contains(path)
            {
                self.inverse.push(path.clone(), (**to).clone());
            }
        }
        for change in std::mem::take(&mut self.changes) {
            if !change.to.is_dir() && self.stays.iter().any(|s| s.starts_with(&change.path)) {
                self.lost
                    .push(format!("{} (holds what stays)", change.path.display()));
                self.leave(change.path, change.to);
            } else {
                self.changes.push(change);
            }
        }
        if let Some(path) = &self.record.overflow {
            self.lost.push(format!(
                "{} and what follows it (more than {TX_CAPTURE_MAX_ENTRIES} paths)",
                path.display()
            ));
        }
        Ok(())
    }
}

/// Takes every path of `record` to its saved state and returns the record of the way back, with
/// what could not be brought back. All that gets replaced is saved before anything changes, and a
/// failure puts back what was already changed. With `force`, what cannot be saved stays in place
/// instead of stopping the swap.
pub(crate) fn swap(
    store: &mut UndoStore,
    gate: &Gate,
    record: &TxRecord,
    force: bool,
) -> Result<(TxRecord, Vec<String>), Failed> {
    store.begin_entry();
    let mut plan = Plan {
        store,
        gate,
        record,
        force,
        budget: TX_CAPTURE_MAX_COPY_BYTES,
        seen: HashSet::new(),
        changes: Vec::new(),
        stays: Vec::new(),
        lost: Vec::new(),
        inverse: record.successor(record.id.clone(), record.command.clone()),
    };
    plan.collect()?;
    let Plan {
        changes,
        mut lost,
        mut inverse,
        ..
    } = plan;

    let mut stripped = Vec::new();
    let mut tried = 0;
    let done = changes
        .iter()
        .try_for_each(|change| {
            tried += 1;
            put(gate, &change.path, &change.to, &mut stripped)
        })
        .and_then(|()| close_dirs(gate, changes.iter().map(|c| (&*c.path, &c.to))));
    if let Err(error) = done {
        return Err(put_back(gate, record, &changes[..tried], error));
    }
    for change in changes {
        let from = if change.same {
            Preimage::Skipped(Box::new(change.to))
        } else {
            change.from
        };
        inverse.push(change.path, from);
    }
    inverse.postimages = Postimages::capture(
        inverse
            .preimages
            .iter()
            .filter(|(path, p)| !matches!(p, Preimage::Skipped(_)) && !inverse.behind_link(path))
            .map(|(path, _)| path.as_path()),
        &HashMap::new(),
        u64::MAX,
        TX_CAPTURE_MAX_ENTRIES,
    );
    lost.append(&mut stripped);
    Ok((inverse, lost))
}

/// Reverses the changes of a swap that stopped, newest first.
fn put_back(
    gate: &Gate,
    record: &TxRecord,
    tried: &[Change],
    mut error: StructuredDiagnostic,
) -> Failed {
    let (mut stuck, mut recreated) = (Vec::new(), false);
    for change in tried.iter().rev() {
        let there = match change.from {
            Preimage::Absent => true,
            Preimage::Dir { .. } => {
                std::fs::symlink_metadata(&change.path).is_ok_and(|m| m.is_dir())
            }
            _ => change.from.matches(&change.path),
        };
        match put(gate, &change.path, &change.from, &mut Vec::new()) {
            Ok(()) => recreated |= !there,
            Err(_) => stuck.push(change.path.display().to_string()),
        }
    }
    if let Err(e) = close_dirs(gate, tried.iter().map(|c| (&*c.path, &c.from))) {
        stuck.push(e.message);
    }
    if stuck.is_empty() {
        let gone = if recreated {
            ", but hard links or attributes of those that had to be recreated may be gone"
        } else {
            ""
        };
        error.message = format!(
            "{}; the files hold their content again{gone}",
            error.message
        );
        return error.into();
    }
    error.message = format!(
        "{}; cannot put back {}; \"undo -f\" brings back what was there",
        error.message,
        stuck.join(", ")
    );
    let command = format!("unfinished restore of {}", record.id);
    let mut left = record.successor(format!("{}_left", record.id), command);
    for change in tried {
        left.push(change.path.clone(), change.from.clone());
    }
    Failed {
        error,
        left: Some(Box::new(left)),
    }
}

fn failed(path: &Path, e: &io::Error) -> StructuredDiagnostic {
    tx_error(Code::Rollback, format!("{}: {e}", path.display()))
}

/// Makes one path what it has to be. A directory is left open for writing until [`close_dirs`].
fn put(
    gate: &Gate,
    path: &Path,
    to: &Preimage,
    stripped: &mut Vec<String>,
) -> Result<(), StructuredDiagnostic> {
    if to.matches(path) {
        return Ok(());
    }
    let place = gate.at(path)?;
    let parents = || match place.parent() {
        Some(parent) => parent.mkdir_all(0o777),
        None => Ok(()),
    };
    // A directory goes, or gives way, only when empty.
    let cleared = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() && !to.is_dir() => place.rmdir(),
        Ok(meta) if !meta.is_dir() && matches!(to, Preimage::Absent | Preimage::Dir { .. }) => {
            place.unlink()
        }
        _ => Ok(()),
    };
    cleared
        .and_then(|()| match to {
            Preimage::Dir { mode } => place
                .mkdir_all(*mode | 0o700)
                .and_then(|()| place.chmod(*mode | 0o700)),
            Preimage::File { snapshot, mode } => parents()
                .and_then(|()| restore_file(&place, snapshot, *mode))
                .map(|whole| {
                    if !whole {
                        stripped.push(format!("the owner or attributes of {}", path.display()));
                    }
                }),
            Preimage::Link { target } => parents().and_then(|()| {
                let beside = place.sibling(temp_name());
                beside.symlink(target)?;
                beside.rename_to(&place).inspect_err(|_| {
                    let _ = beside.unlink();
                })
            }),
            Preimage::Absent | Preimage::Lost(_) | Preimage::Skipped(_) => Ok(()),
        })
        .map_err(|e| failed(path, &e))
}

/// Gives directories their modes, deepest first, to close one after what is in it.
fn close_dirs<'a>(
    gate: &Gate,
    written: impl Iterator<Item = (&'a Path, &'a Preimage)>,
) -> Result<(), StructuredDiagnostic> {
    let mut dirs: Vec<_> = written
        .filter_map(|(path, to)| match to {
            Preimage::Dir { mode } => Some((path, to, *mode)),
            _ => None,
        })
        .collect();
    dirs.sort_by_key(|(path, ..)| Reverse(path.components().count()));
    for (path, to, mode) in dirs {
        if !to.matches(path) {
            gate.at(path)?.chmod(mode).map_err(|e| failed(path, &e))?;
        }
    }
    Ok(())
}

fn temp_name() -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!(".koa-undo-{}-{seq}", std::process::id())
}

/// Replaces the name with a new file, so that no link is followed, no other file changes and a
/// killed koa leaves the old file or the new one. The saved file itself is written instead when
/// other names share it, or when a new file cannot stand in for it. Returns false when the owner or
/// attributes of the file that was there could not be passed on.
fn restore_file(place: &Place, snapshot: &Snapshot, mode: u32) -> io::Result<bool> {
    let present = place.metadata(false).ok().filter(Metadata::is_file);
    let same = present
        .as_ref()
        .is_some_and(|m| (m.dev(), m.ino()) == snapshot.inode);
    let fill = |file: &mut File| {
        snapshot.restore(file)?;
        file.set_permissions(Permissions::from_mode(mode))
    };
    let in_place = || {
        let mut file = place.open(OFlag::O_WRONLY | OFlag::O_NOFOLLOW, 0)?;
        // A full disk is found before the old content is touched.
        if let Ok(len @ 1..) = i64::try_from(snapshot.len()) {
            posix_fallocate(file.as_raw_fd(), 0, len)?;
        }
        file.set_len(snapshot.len())?;
        fill(&mut file)?;
        Ok(true)
    };
    if same && present.as_ref().is_some_and(|m| m.nlink() > 1) {
        return in_place();
    }
    let beside = place.sibling(temp_name());
    let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL;
    let mut file = match beside.open(flags, 0o600) {
        Err(e) if same && e.kind() == io::ErrorKind::PermissionDenied => return in_place(),
        other => other?,
    };
    // Before the mode is set: a change of owner clears the set-id bits.
    let passed = present.is_none_or(|old| {
        place
            .open(OFlag::O_RDONLY | OFlag::O_NOFOLLOW, 0)
            .and_then(|from| pass_on(&from, &old, &file))
            .is_ok()
    });
    if same && !passed {
        let _ = beside.unlink();
        return in_place();
    }
    fill(&mut file)
        .and_then(|()| beside.rename_to(place))
        .inspect_err(|_| {
            let _ = beside.unlink();
        })?;
    Ok(passed)
}

fn pass_on(from: &File, old: &Metadata, to: &File) -> io::Result<()> {
    let new = to.metadata()?;
    if (old.uid(), old.gid()) != (new.uid(), new.gid()) {
        fchown(to, Some(old.uid()), Some(old.gid()))?;
    }
    copy_xattrs(from, to)
}
