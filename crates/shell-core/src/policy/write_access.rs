use std::path::PathBuf;

use serde::{Deserialize, Serialize};

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(from = "Option<Vec<PathBuf>>", into = "Option<Vec<PathBuf>>")]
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

impl From<WriteAccess> for Option<Vec<PathBuf>> {
    fn from(access: WriteAccess) -> Self {
        match access {
            WriteAccess::Unrestricted => None,
            WriteAccess::ReadOnly => Some(Vec::new()),
            WriteAccess::Roots(roots) => Some(roots),
        }
    }
}
