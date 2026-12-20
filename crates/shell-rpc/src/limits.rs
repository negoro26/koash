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
    #[cfg(test)]
    pub(crate) fn plain(memory_mb: u64) -> Self {
        Self {
            memory_mb,
            memory_source: MemorySource::Variable,
            idle_secs: DEFAULT_IDLE_SECS,
        }
    }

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
mod tests {
    use super::*;

    fn memory(text: &str) -> Result<u64, String> {
        parse_memory(Some(OsStr::new(text)), None)
            .map(|(mb, _)| mb)
            .map_err(|e| e.message)
    }

    fn server(memory_mb: u64, idle_secs: u64) -> Server {
        Server {
            memory_mb,
            memory_source: MemorySource::Variable,
            idle_secs,
        }
    }

    #[test]
    fn the_default_is_a_quarter_of_the_memory_between_two_and_sixteen_gib() {
        assert_eq!(default_memory(Some(64 * 1024)), 16 * 1024);
        assert_eq!(default_memory(Some(32 * 1024)), 8 * 1024);
        assert_eq!(default_memory(Some(16 * 1024)), 4 * 1024);
        assert_eq!(default_memory(Some(4 * 1024)), 2 * 1024);
        assert_eq!(default_memory(Some(512)), 2 * 1024);
        assert_eq!(default_memory(Some(1024 * 1024)), 16 * 1024);
        assert_eq!(default_memory(None), 4096);
        let (mb, source) = parse_memory(None, Some(32 * 1024)).unwrap();
        assert_eq!((mb, source), (8192, MemorySource::Budget(Some(32 * 1024))));
        assert!(source.describe().contains("32768 MiB"));
    }

    #[test]
    fn the_variable_overrides_the_default_and_says_so() {
        let (mb, source) = parse_memory(Some(OsStr::new("3000")), Some(64 * 1024)).unwrap();
        assert_eq!((mb, source), (3000, MemorySource::Variable));
        assert!(source.describe().contains("KOA_SESSION_MEMORY_MB"));
    }

    #[test]
    fn the_memory_limit_has_a_floor_and_a_ceiling_when_given() {
        assert_eq!(memory("1024"), Ok(1024));
        assert!(memory("1023").unwrap_err().contains("below the 1024 MiB"));
        assert_eq!(memory("16777216"), Ok(16 * 1024 * 1024));
        let wrapping = (1u64 << 44).to_string();
        assert!(memory(&wrapping).unwrap_err().contains("above the"));
        assert!(memory("lots").unwrap_err().contains("not a number"));
    }

    #[test]
    fn a_session_can_ask_for_less_memory_never_more() {
        let server = server(4096, 900);
        assert_eq!(server.grant_new(None, None).unwrap().memory_mb, 4096);
        assert_eq!(server.grant_new(Some(2048), None).unwrap().memory_mb, 2048);
        let more = server.grant_new(Some(4097), None).unwrap_err();
        assert_eq!(more.code, Code::Param);
        assert!(more.message.contains("4096"), "{}", more.message);
        assert!(
            server
                .grant_new(Some(10), None)
                .unwrap_err()
                .message
                .contains("1024")
        );
    }

    #[test]
    fn a_fork_inherits_its_parents_memory_and_cannot_exceed_it() {
        let server = server(8192, 900);
        let parent = Granted {
            memory_mb: 2048,
            idle_secs: 60,
        };
        assert_eq!(
            server.grant_fork(parent, None, None).unwrap().memory_mb,
            2048
        );
        assert_eq!(
            server
                .grant_fork(parent, Some(1024), None)
                .unwrap()
                .memory_mb,
            1024
        );
        let more = server.grant_fork(parent, Some(4096), None).unwrap_err();
        assert!(more.message.contains("2048") && more.message.contains("parent"));
    }

    #[test]
    fn idle_time_defaults_to_fifteen_minutes_five_for_forks_and_only_shortens() {
        assert_eq!(parse_idle(None).unwrap(), 900);
        assert_eq!(parse_idle(Some(OsStr::new("60"))).unwrap(), 60);
        for bad in ["0", "-3", "soon", "", "99999999"] {
            let error = parse_idle(Some(OsStr::new(bad))).unwrap_err();
            assert!(error.message.contains("KOA_SESSION_IDLE_SECS"), "{bad}");
        }
        let long = server(4096, 900);
        let parent = long.defaults();
        assert_eq!(long.grant_new(None, None).unwrap().idle_secs, 900);
        assert_eq!(long.grant_new(None, Some(30)).unwrap().idle_secs, 30);
        assert!(
            long.grant_new(None, Some(901))
                .unwrap_err()
                .message
                .contains("900")
        );
        assert_eq!(long.grant_fork(parent, None, None).unwrap().idle_secs, 300);
        assert_eq!(
            long.grant_fork(parent, None, Some(300)).unwrap().idle_secs,
            300
        );
        assert!(long.grant_fork(parent, None, Some(301)).is_err());
        let short = server(4096, 120);
        assert_eq!(
            short
                .grant_fork(short.defaults(), None, None)
                .unwrap()
                .idle_secs,
            120
        );
        assert!(short.grant_fork(short.defaults(), None, Some(121)).is_err());
    }

    #[test]
    fn the_session_limit_defaults_to_256_and_refuses_zero_and_text() {
        assert_eq!(parse_sessions(None).unwrap(), 256);
        assert_eq!(parse_sessions(Some(OsStr::new("3"))).unwrap(), 3);
        for bad in ["0", "-1", "many", ""] {
            let error = parse_sessions(Some(OsStr::new(bad))).unwrap_err();
            assert!(error.message.contains("KOA_MAX_SESSIONS"), "{bad}");
        }
    }

    #[test]
    fn cgroups_are_on_unless_said_off_and_a_typo_is_refused() {
        assert!(parse_cgroups(None).unwrap());
        for on in ["on", "1", "yes"] {
            assert!(parse_cgroups(Some(OsStr::new(on))).unwrap(), "{on}");
        }
        for off in ["off", "0", "no"] {
            assert!(!parse_cgroups(Some(OsStr::new(off))).unwrap(), "{off}");
        }
        for bad in ["OFF", "false", ""] {
            let error = parse_cgroups(Some(OsStr::new(bad))).unwrap_err();
            assert!(error.message.contains("KOA_SESSION_CGROUPS"), "{bad}");
        }
    }
}
