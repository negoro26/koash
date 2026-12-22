use std::ffi::OsStr;

use nix::sys::resource::Resource;
use shell_core::value::{Code, StructuredDiagnostic};

const MEMORY_VARIABLE: &str = "KOA_SESSION_MEMORY_MB";
const SESSIONS_VARIABLE: &str = "KOA_MAX_SESSIONS";
const CGROUPS_VARIABLE: &str = "KOA_SESSION_CGROUPS";
const IDLE_VARIABLE: &str = "KOA_SESSION_IDLE_SECS";
const SWEEP_VARIABLE: &str = "KOA_SWEEP_SECS";
const DEFAULT_SWEEP_SECS: u64 = 30;
const UNKNOWN_BUDGET_MB: u64 = 4096;
const DEFAULT_MEMORY_FLOOR_MB: u64 = 2048;
const DEFAULT_MEMORY_CEILING_MB: u64 = 16 * 1024;
const MIN_MEMORY_MB: u64 = 1024;
const DEFAULT_IDLE_SECS: u64 = 900;
const FORK_IDLE_SECS: u64 = 300;
const MAX_IDLE_SECS: u64 = 7 * 24 * 3600;
const MAX_MEMORY_MB: u64 = 16 * 1024 * 1024;
const DEFAULT_SESSIONS: usize = 256;

pub(crate) const PIDS_MAX: u64 = 1024;

fn refuse(name: &str, raw: &OsStr, why: &str) -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Param,
        format!("{name}={} {why}", raw.to_string_lossy()),
        None,
        None,
    )
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum MemorySource {
    Variable,
    Budget(Option<u64>),
}

impl MemorySource {
    pub(crate) fn describe(self) -> String {
        match self {
            Self::Variable => format!("from {MEMORY_VARIABLE}"),
            Self::Budget(Some(mb)) => format!("the default, a quarter of {mb} MiB of memory"),
            Self::Budget(None) => "the default; the memory size is unknown".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct Granted {
    pub memory_mb: u64,
    pub idle_secs: u64,
}

fn default_memory(budget_mb: Option<u64>) -> u64 {
    (budget_mb.unwrap_or(UNKNOWN_BUDGET_MB * 4) / 4)
        .clamp(DEFAULT_MEMORY_FLOOR_MB, DEFAULT_MEMORY_CEILING_MB)
}

fn parse_memory(
    raw: Option<&OsStr>,
    budget_mb: Option<u64>,
) -> Result<(u64, MemorySource), StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok((default_memory(budget_mb), MemorySource::Budget(budget_mb)));
    };
    let bad = |why: &str| refuse(MEMORY_VARIABLE, raw, why);
    match raw.to_str().and_then(|text| text.parse::<u64>().ok()) {
        Some(mb) if mb > MAX_MEMORY_MB => Err(bad(&format!(
            "is above the {MAX_MEMORY_MB} MiB this server accepts"
        ))),
        Some(mb) if mb >= MIN_MEMORY_MB => Ok((mb, MemorySource::Variable)),
        Some(_) => Err(bad(&format!(
            "is below the {MIN_MEMORY_MB} MiB a worker needs to start"
        ))),
        None => Err(bad("is not a number of MiB")),
    }
}

fn parse_idle(raw: Option<&OsStr>) -> Result<u64, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_IDLE_SECS);
    };
    match raw.to_str().and_then(|text| text.parse::<u64>().ok()) {
        Some(secs) if (1..=MAX_IDLE_SECS).contains(&secs) => Ok(secs),
        _ => Err(refuse(
            IDLE_VARIABLE,
            raw,
            &format!("is not a number of seconds from 1 to {MAX_IDLE_SECS}"),
        )),
    }
}

fn asked(
    name: &str,
    requested: Option<u64>,
    default: u64,
    floor: u64,
    ceiling: u64,
    ceiling_of: &str,
) -> Result<u64, StructuredDiagnostic> {
    let Some(requested) = requested else {
        return Ok(default);
    };
    let refused = |why: String| StructuredDiagnostic::new(Code::Param, why, None, None);
    if requested > ceiling {
        return Err(refused(format!(
            "{name} {requested} is above the {ceiling} {ceiling_of} allows"
        )));
    }
    if requested < floor {
        return Err(refused(format!(
            "{name} {requested} is below the {floor} minimum"
        )));
    }
    Ok(requested)
}

pub(crate) struct Server {
    pub memory_mb: u64,
    pub memory_source: MemorySource,
    pub idle_secs: u64,
}

impl Server {
    pub(crate) fn from_environment() -> Result<Self, StructuredDiagnostic> {
        let raw = std::env::var_os(MEMORY_VARIABLE);
        let budget = raw
            .is_none()
            .then(crate::cgroup::memory_budget_mb)
            .flatten();
        let (memory_mb, memory_source) = parse_memory(raw.as_deref(), budget)?;
        let idle_secs = parse_idle(std::env::var_os(IDLE_VARIABLE).as_deref())?;
        Ok(Self {
            memory_mb,
            memory_source,
            idle_secs,
        })
    }

    pub(crate) fn defaults(&self) -> Granted {
        Granted {
            memory_mb: self.memory_mb,
            idle_secs: self.idle_secs,
        }
    }

    pub(crate) fn grant_new(
        &self,
        memory_mb: Option<u64>,
        idle_secs: Option<u64>,
    ) -> Result<Granted, StructuredDiagnostic> {
        self.grant(
            memory_mb,
            idle_secs,
            self.memory_mb,
            self.idle_secs,
            "the server",
        )
    }

    pub(crate) fn grant_fork(
        &self,
        parent: Granted,
        memory_mb: Option<u64>,
        idle_secs: Option<u64>,
    ) -> Result<Granted, StructuredDiagnostic> {
        let fork_idle = self.idle_secs.min(FORK_IDLE_SECS);
        let memory = asked(
            "memory_mb",
            memory_mb,
            parent.memory_mb,
            MIN_MEMORY_MB,
            parent.memory_mb,
            "the parent session",
        )?;
        let idle = asked("idle_secs", idle_secs, fork_idle, 1, fork_idle, "the fork")?;
        Ok(Granted {
            memory_mb: memory,
            idle_secs: idle,
        })
    }

    fn grant(
        &self,
        memory_mb: Option<u64>,
        idle_secs: Option<u64>,
        memory_ceiling: u64,
        idle_ceiling: u64,
        who: &str,
    ) -> Result<Granted, StructuredDiagnostic> {
        Ok(Granted {
            memory_mb: asked(
                "memory_mb",
                memory_mb,
                memory_ceiling,
                MIN_MEMORY_MB,
                memory_ceiling,
                who,
            )?,
            idle_secs: asked("idle_secs", idle_secs, idle_ceiling, 1, idle_ceiling, who)?,
        })
    }
}

fn parse_sessions(raw: Option<&OsStr>) -> Result<usize, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_SESSIONS);
    };
    match raw.to_str().and_then(|text| text.parse::<usize>().ok()) {
        Some(n) if n >= 1 => Ok(n),
        _ => Err(refuse(
            SESSIONS_VARIABLE,
            raw,
            "is not a positive number of sessions",
        )),
    }
}

pub(crate) fn max_sessions() -> Result<usize, StructuredDiagnostic> {
    parse_sessions(std::env::var_os(SESSIONS_VARIABLE).as_deref())
}

fn parse_cgroups(raw: Option<&OsStr>) -> Result<bool, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(true);
    };
    match raw.to_str() {
        Some("on" | "1" | "yes") => Ok(true),
        Some("off" | "0" | "no") => Ok(false),
        _ => Err(refuse(CGROUPS_VARIABLE, raw, "is not on or off")),
    }
}

pub(crate) fn cgroups_wanted() -> Result<bool, StructuredDiagnostic> {
    parse_cgroups(std::env::var_os(CGROUPS_VARIABLE).as_deref())
}

fn parse_sweep(raw: Option<&OsStr>) -> Result<std::time::Duration, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(std::time::Duration::from_secs(DEFAULT_SWEEP_SECS));
    };
    match raw.to_str().and_then(|text| text.parse::<u64>().ok()) {
        Some(secs) if secs >= 1 => Ok(std::time::Duration::from_secs(secs)),
        _ => Err(refuse(
            SWEEP_VARIABLE,
            raw,
            "is not a positive number of seconds",
        )),
    }
}

pub(crate) fn sweep_interval() -> Result<std::time::Duration, StructuredDiagnostic> {
    parse_sweep(std::env::var_os(SWEEP_VARIABLE).as_deref())
}

pub(crate) const SESSIONS_NAME: &str = SESSIONS_VARIABLE;

pub(crate) fn cap_worker(memory_mb: u64) -> Result<(), StructuredDiagnostic> {
    let data = memory_mb.checked_mul(1 << 20).ok_or_else(|| {
        StructuredDiagnostic::new(
            Code::Param,
            "the memory limit does not fit in bytes",
            None,
            None,
        )
    })?;
    shell_core::cap_process(&[(Resource::RLIMIT_DATA, data)])
}

#[cfg(test)]
#[path = "../tests/unit/limits.rs"]
mod tests;
