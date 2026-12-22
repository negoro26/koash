use std::fmt;
use std::num::ParseIntError;
use std::str::FromStr;

use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Mebibytes(pub(crate) u64);

impl Mebibytes {
    pub(crate) const fn from_kib(kib: u64) -> Self {
        Self(kib >> 10)
    }

    pub(crate) const fn from_bytes(bytes: u64) -> Self {
        Self(bytes >> 20)
    }

    pub(crate) fn bytes(self) -> Option<u64> {
        self.0.checked_mul(1 << 20)
    }
}

impl fmt::Display for Mebibytes {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

impl FromStr for Mebibytes {
    type Err = ParseIntError;

    fn from_str(text: &str) -> Result<Self, Self::Err> {
        text.parse().map(Self)
    }
}
