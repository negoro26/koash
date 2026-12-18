use std::fmt;
use std::process::ExitCode;

use serde::{Deserialize, Serialize};

#[derive(
    Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Default, Serialize, Deserialize,
)]
#[serde(transparent)]
pub struct Status(i32);

impl Status {
    pub const OK: Self = Self(0);
    pub const FAILURE: Self = Self(1);
    pub const USAGE: Self = Self(2);
    pub const KILLED: Self = Self(124);
    pub const NOT_EXECUTABLE: Self = Self(126);
    pub const NOT_FOUND: Self = Self(127);
    pub const INTERRUPTED: Self = Self::signaled(2);
    pub const BROKEN_PIPE: Self = Self::signaled(13);
    pub const READ_TIMEOUT: Self = Self::signaled(14);

    pub const fn from_code(code: i32) -> Self {
        Self(code)
    }

    pub const fn from_operand(operand: i64) -> Self {
        Self((operand & 0xff) as i32)
    }

    pub const fn signaled(signal: i32) -> Self {
        Self(128 + signal)
    }

    pub const fn from_success(success: bool) -> Self {
        if success { Self::OK } else { Self::FAILURE }
    }

    pub const fn negated(self) -> Self {
        Self::from_success(!self.is_ok())
    }

    pub const fn code(self) -> i32 {
        self.0
    }

    pub const fn is_ok(self) -> bool {
        self.0 == 0
    }
}

impl From<Status> for ExitCode {
    fn from(status: Status) -> Self {
        ExitCode::from((status.0 & 0xff) as u8)
    }
}

impl fmt::Display for Status {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}
