use std::ffi::OsStr;

use nix::sys::resource::Resource;
use shell_value::{Code, StructuredDiagnostic};

const MEMORY_VARIABLE: &str = "KOA_SESSION_MEMORY_MB";
const SESSIONS_VARIABLE: &str = "KOA_MAX_SESSIONS";
const CGROUPS_VARIABLE: &str = "KOA_SESSION_CGROUPS";
const DEFAULT_MEMORY_MB: u64 = 4096;
const MIN_MEMORY_MB: u64 = 1024;
const MAX_MEMORY_MB: u64 = 16 * 1024 * 1024;
const DEFAULT_SESSIONS: usize = 256;
const ADDRESS_SPACE_SLACK: u64 = 512 << 20;

pub(crate) const PIDS_MAX: u64 = 1024;

fn refuse(name: &str, raw: &OsStr, why: &str) -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Param,
        format!("{name}={} {why}", raw.to_string_lossy()),
        None,
        None,
    )
}

fn parse_memory(raw: Option<&OsStr>) -> Result<u64, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(DEFAULT_MEMORY_MB);
    };
    let bad = |why: &str| refuse(MEMORY_VARIABLE, raw, why);
    match raw.to_str().and_then(|text| text.parse::<u64>().ok()) {
        Some(mb) if mb > MAX_MEMORY_MB => Err(bad(&format!(
            "is above the {MAX_MEMORY_MB} MiB this server accepts"
        ))),
        Some(mb) if mb >= MIN_MEMORY_MB => Ok(mb),
        Some(_) => Err(bad(&format!(
            "is below the {MIN_MEMORY_MB} MiB a worker needs to start"
        ))),
        None => Err(bad("is not a number of MiB")),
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

pub(crate) fn memory_mb() -> Result<u64, StructuredDiagnostic> {
    parse_memory(std::env::var_os(MEMORY_VARIABLE).as_deref())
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
    shell_kernel::cap_process(&[
        (Resource::RLIMIT_DATA, data),
        (
            Resource::RLIMIT_AS,
            data.saturating_add(ADDRESS_SPACE_SLACK),
        ),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn memory(text: &str) -> Result<u64, String> {
        parse_memory(Some(OsStr::new(text))).map_err(|e| e.message)
    }

    #[test]
    fn the_memory_limit_has_a_default_a_floor_and_a_ceiling() {
        assert_eq!(parse_memory(None).unwrap(), 4096);
        assert_eq!(memory("1024"), Ok(1024));
        assert!(memory("1023").unwrap_err().contains("below the 1024 MiB"));
        assert_eq!(memory("16777216"), Ok(16 * 1024 * 1024));
        let wrapping = (1u64 << 44).to_string();
        assert!(memory(&wrapping).unwrap_err().contains("above the"));
        assert!(memory("lots").unwrap_err().contains("not a number"));
    }

    #[test]
    fn every_accepted_memory_limit_fits_in_bytes_with_the_address_space_slack() {
        let most = MAX_MEMORY_MB.checked_mul(1 << 20).unwrap();
        assert!(most.checked_add(ADDRESS_SPACE_SLACK).is_some());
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
