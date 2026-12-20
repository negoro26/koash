use std::io;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use crate::sys::fs_util::{DirFd, Lease, open_unfollowed, reflink, state_dir};

#[derive(Debug)]
pub struct Snapshot {
    dir: Arc<DirFd>,
    name: String,
    copied: u64,
}

impl Snapshot {
    pub(crate) fn open(&self) -> io::Result<std::fs::File> {
        self.dir.open_file(&self.name)
    }

    pub(crate) fn copied_bytes(&self) -> u64 {
        self.copied
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = self.dir.remove_file(&self.name);
    }
}

pub(crate) enum SnapshotError {
    OverBudget,
    Io(io::Error),
}

struct Open {
    dir: Arc<DirFd>,
    undo: DirFd,
    _lease: Lease,
}

pub(crate) struct UndoStore {
    root: PathBuf,
    session_id: String,
    next: u64,
    open: Option<Open>,
}

impl UndoStore {
    pub(crate) fn new(root: PathBuf, session_id: String) -> Self {
        Self {
            root,
            session_id,
            next: 0,
            open: None,
        }
    }

    pub(crate) fn prepare(&mut self) -> io::Result<PathBuf> {
        let _ = self.walked_dir()?;
        Ok(self.root.join(".koa").join("undo").join(&self.session_id))
    }

    pub(crate) fn snapshot(
        &mut self,
        src: &Path,
        len: u64,
        copy_budget: u64,
    ) -> Result<Snapshot, SnapshotError> {
        self.next += 1;
        let name = format!("snap-{}", self.next);
        let dir = self.walked_dir().map_err(SnapshotError::Io)?;
        let mut to = dir.create_private_file(&name).map_err(SnapshotError::Io)?;
        let mut snap = Snapshot {
            dir,
            name,
            copied: 0,
        };
        let mut from = open_unfollowed(src).map_err(SnapshotError::Io)?;
        if reflink(&from, &to).is_ok() {
            return Ok(snap);
        }
        if len > copy_budget {
            return Err(SnapshotError::OverBudget);
        }
        snap.copied = io::copy(&mut from, &mut to).map_err(SnapshotError::Io)?;
        Ok(snap)
    }

    fn walked_dir(&mut self) -> io::Result<Arc<DirFd>> {
        let Some(open) = &self.open else {
            let (undo, dir) = walk(&self.root, &self.session_id, true)?;
            let lease = Lease::acquire(&dir)?;
            let dir = Arc::new(dir);
            self.open = Some(Open {
                dir: Arc::clone(&dir),
                undo,
                _lease: lease,
            });
            return Ok(dir);
        };
        let (_, current) = walk(&self.root, &self.session_id, false)?;
        if current.identity()? != open.dir.identity()? {
            return Err(io::Error::new(
                io::ErrorKind::PermissionDenied,
                "the undo store directory was replaced",
            ));
        }
        Ok(Arc::clone(&open.dir))
    }
}

fn walk(root: &Path, session_id: &str, create: bool) -> io::Result<(DirFd, DirFd)> {
    let undo = state_dir(root, create)?.child("undo", create)?;
    let dir = undo.child(session_id, create)?;
    Ok((undo, dir))
}

impl Drop for UndoStore {
    fn drop(&mut self) {
        if let Some(open) = &self.open {
            open.dir.clear();
            let _ = open.undo.remove_dir(&self.session_id);
        }
    }
}
