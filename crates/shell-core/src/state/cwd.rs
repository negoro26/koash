use std::ffi::OsStr;
use std::fs::OpenOptions;
use std::ops::Deref;
use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::os::unix::ffi::{OsStrExt, OsStringExt};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use nix::libc::{O_DIRECTORY, O_PATH};
use serde::{Deserialize, Serialize};

use crate::stored_path::StoredPath;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
#[serde(from = "StoredPath", into = "StoredPath")]
pub struct Cwd {
    path: PathBuf,
    held: Option<Arc<OwnedFd>>,
}

impl Cwd {
    pub(crate) fn held(&self) -> Option<BorrowedFd<'_>> {
        self.held.as_ref().map(|dir| dir.as_fd())
    }
}

impl Deref for Cwd {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.path
    }
}

impl From<PathBuf> for Cwd {
    fn from(path: PathBuf) -> Self {
        let held = open_dir(&path).or_else(|| {
            let own = deleted_process_cwd().is_some_and(|gone| gone == path);
            own.then(|| open_dir(Path::new("."))).flatten()
        });
        Self {
            path,
            held: held.map(Arc::new),
        }
    }
}

impl From<StoredPath> for Cwd {
    fn from(stored: StoredPath) -> Self {
        PathBuf::from(stored).into()
    }
}

impl From<Cwd> for StoredPath {
    fn from(cwd: Cwd) -> Self {
        cwd.path.into()
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "O_PATH holds the current directory itself; nothing is read or written through it"
)]
pub(crate) fn open_dir(path: &Path) -> Option<OwnedFd> {
    OpenOptions::new()
        .read(true)
        .custom_flags(O_PATH | O_DIRECTORY)
        .open(path)
        .ok()
        .map(OwnedFd::from)
}

pub(crate) fn deleted_process_cwd() -> Option<PathBuf> {
    let link = std::fs::read_link("/proc/self/cwd").ok()?;
    let mut name = link.into_os_string().into_vec();
    let kept = name.strip_suffix(b" (deleted)")?.len();
    name.truncate(kept);
    let path = PathBuf::from(OsStr::from_bytes(&name));
    (!path.exists()).then_some(path)
}
