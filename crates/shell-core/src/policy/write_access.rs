use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::stored_path::StoredPath;

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<Vec<StoredPath>>", into = "Option<Vec<StoredPath>>")]
pub enum WriteAccess {
    #[default]
    Unrestricted,
    ReadOnly,
    Roots(Vec<PathBuf>),
}

impl WriteAccess {
    pub fn roots(&self) -> Option<&[PathBuf]> {
        match self {
            Self::Unrestricted => None,
            Self::ReadOnly => Some(&[]),
            Self::Roots(roots) => Some(roots),
        }
    }

    pub fn is_restricted(&self) -> bool {
        self.roots().is_some()
    }
}

impl From<Vec<PathBuf>> for WriteAccess {
    fn from(roots: Vec<PathBuf>) -> Self {
        if roots.is_empty() {
            Self::ReadOnly
        } else {
            Self::Roots(roots)
        }
    }
}

impl From<Option<Vec<PathBuf>>> for WriteAccess {
    fn from(listed: Option<Vec<PathBuf>>) -> Self {
        listed.map_or(Self::Unrestricted, Self::from)
    }
}

impl From<Option<Vec<StoredPath>>> for WriteAccess {
    fn from(stored: Option<Vec<StoredPath>>) -> Self {
        let roots = stored.map(|list| list.into_iter().map(PathBuf::from).collect());
        roots.map_or(Self::Unrestricted, |roots: Vec<PathBuf>| roots.into())
    }
}

impl From<WriteAccess> for Option<Vec<StoredPath>> {
    fn from(access: WriteAccess) -> Self {
        match access {
            WriteAccess::Unrestricted => None,
            WriteAccess::ReadOnly => Some(Vec::new()),
            WriteAccess::Roots(roots) => Some(roots.into_iter().map(StoredPath::from).collect()),
        }
    }
}
