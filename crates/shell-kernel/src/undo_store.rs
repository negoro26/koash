use std::io;
use std::path::{Path, PathBuf};

use crate::fs_util::{
    Lease, create_private_file, open_unfollowed, private_dir, reflink, state_dir,
};

#[derive(Debug)]
pub struct Snapshot {
    path: PathBuf,
    copied: u64,
}

impl Snapshot {
    pub fn path(&self) -> &Path {
        &self.path
    }

    pub(crate) fn copied_bytes(&self) -> u64 {
        self.copied
    }
}

impl Drop for Snapshot {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.path);
    }
}

pub(crate) enum SnapshotError {
    OverBudget,
    Io(io::Error),
}

pub(crate) struct UndoStore {
    root: PathBuf,
    session_id: String,
    next: u64,
    open: Option<(PathBuf, Lease)>,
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

    pub(crate) fn snapshot(
        &mut self,
        src: &Path,
        len: u64,
        copy_budget: u64,
    ) -> Result<Snapshot, SnapshotError> {
        self.next += 1;
        let name = format!("snap-{}", self.next);
        let path = self.dir().map_err(SnapshotError::Io)?.join(name);
        let mut to = create_private_file(&path).map_err(SnapshotError::Io)?;
        let mut snap = Snapshot { path, copied: 0 };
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

    fn dir(&mut self) -> io::Result<&Path> {
        let open = match &mut self.open {
            Some(open) => open,
            slot @ None => slot.insert(create_dir(&self.root, &self.session_id)?),
        };
        Ok(&open.0)
    }
}

fn create_dir(root: &Path, session_id: &str) -> io::Result<(PathBuf, Lease)> {
    let undo = state_dir(root)?.join("undo");
    private_dir(&undo)?;
    let dir = undo.join(session_id);
    private_dir(&dir)?;
    let lease = Lease::acquire(&dir)?;
    Ok((dir, lease))
}

impl Drop for UndoStore {
    fn drop(&mut self) {
        if let Some((dir, _)) = &self.open {
            let _ = std::fs::remove_dir_all(dir);
        }
    }
}
