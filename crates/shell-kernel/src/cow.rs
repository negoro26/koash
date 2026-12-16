use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use rustc_hash::FxHashMap;
use shell_value::StructuredDiagnostic;

use crate::fs_util::{Lease, LeaseError, state_dir, state_subdir, sweep_unleased_dirs};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MutationState {
    Modified,
    Whiteout,
}

pub struct CowWorkspace {
    pub session_id: String,
    pub root: PathBuf,
    pub session_dir: PathBuf,
    pub work_dir: PathBuf,
    pub mutations: FxHashMap<PathBuf, MutationState>,
    _lease: Lease,
}

impl CowWorkspace {
    pub fn new(root: &Path, session_id: &str) -> Result<Self, StructuredDiagnostic> {
        let dir_error = |e: std::io::Error| StructuredDiagnostic::from_io("E_COW_DIR", &e, None);
        let session_dir = state_dir(root)
            .map_err(dir_error)?
            .join("sessions")
            .join(session_id);
        let work_dir = session_dir.join("work");
        std::fs::create_dir_all(&work_dir).map_err(dir_error)?;
        let lease = Lease::acquire(&session_dir).map_err(|e| match e {
            LeaseError::Io(e) => StructuredDiagnostic::from_io("E_COW_LOCK", &e, None),
            LeaseError::Held => StructuredDiagnostic::new(
                "E_COW_LEASE",
                format!("failed to acquire lease lock for `{session_id}`"),
                None,
                None,
            ),
        })?;
        Ok(Self {
            session_id: session_id.to_string(),
            root: root.to_path_buf(),
            session_dir,
            work_dir,
            mutations: FxHashMap::default(),
            _lease: lease,
        })
    }

    pub fn diff(&self) -> Vec<(String, &'static str)> {
        let mut out: Vec<_> = self
            .mutations
            .iter()
            .map(|(path, state)| {
                let label = match state {
                    MutationState::Modified => "modified",
                    MutationState::Whiteout => "deleted",
                };
                (path.to_string_lossy().to_string(), label)
            })
            .collect();
        out.sort();
        out
    }

    pub fn merge(&mut self) -> Result<Vec<String>, StructuredDiagnostic> {
        let merge_error =
            |e: std::io::Error| StructuredDiagnostic::from_io("E_COW_MERGE", &e, None);
        let mut merged = Vec::new();
        for (rel, state) in std::mem::take(&mut self.mutations) {
            let dst = self.root.join(&rel);
            match state {
                MutationState::Modified => {
                    let src = self.work_dir.join(&rel);
                    if let Some(parent) = dst.parent() {
                        std::fs::create_dir_all(parent).map_err(merge_error)?;
                    }
                    if std::fs::rename(&src, &dst).is_err() {
                        std::fs::copy(&src, &dst).map_err(merge_error)?;
                        let _ = std::fs::remove_file(&src);
                    }
                }
                MutationState::Whiteout if dst.is_file() => {
                    std::fs::remove_file(&dst).map_err(merge_error)?;
                }
                MutationState::Whiteout => {}
            }
            merged.push(rel.to_string_lossy().to_string());
        }
        Ok(merged)
    }

    pub fn sweep_orphans(root: &Path) -> usize {
        ["sessions", "undo"]
            .into_iter()
            .filter_map(|child| state_subdir(root, child))
            .map(|dir| sweep_unleased_dirs(&dir))
            .sum()
    }

    pub fn sweep_stale_spills(max_age: Duration) -> usize {
        let Ok(entries) = std::fs::read_dir(std::env::temp_dir()) else {
            return 0;
        };
        let stale = |entry: &std::fs::DirEntry| {
            let age = entry.metadata().and_then(|m| m.modified()).ok();
            let age = age.and_then(|modified| SystemTime::now().duration_since(modified).ok());
            entry
                .file_name()
                .to_string_lossy()
                .starts_with("koa-spill-")
                && age.is_some_and(|age| age > max_age)
        };
        entries
            .flatten()
            .filter(stale)
            .filter(|entry| std::fs::remove_file(entry.path()).is_ok())
            .count()
    }
}

impl Drop for CowWorkspace {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.session_dir);
    }
}
