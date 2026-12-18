use nix::sys::resource::Resource;
use shell_value::{Code, StructuredDiagnostic};

const MEMORY_VARIABLE: &str = "KOA_SESSION_MEMORY_MB";
const DEFAULT_MEMORY_MB: u64 = 4096;
const MIN_MEMORY_MB: u64 = 1024;
const ADDRESS_SPACE_SLACK: u64 = 512 << 20;

pub(crate) const PIDS_MAX: u64 = 1024;

pub(crate) fn memory_mb() -> Result<u64, StructuredDiagnostic> {
    let Some(raw) = std::env::var_os(MEMORY_VARIABLE) else {
        return Ok(DEFAULT_MEMORY_MB);
    };
    let refuse = |why: &str| {
        StructuredDiagnostic::new(
            Code::Param,
            format!("{MEMORY_VARIABLE}={} {why}", raw.to_string_lossy()),
            None,
            None,
        )
    };
    match raw.to_str().and_then(|text| text.parse::<u64>().ok()) {
        Some(mb) if mb >= MIN_MEMORY_MB => Ok(mb),
        Some(_) => Err(refuse(&format!(
            "is below the {MIN_MEMORY_MB} MiB a worker needs to start"
        ))),
        None => Err(refuse("is not a number of MiB")),
    }
}

pub(crate) fn cap_worker(memory_mb: u64) -> Result<(), StructuredDiagnostic> {
    let data = memory_mb << 20;
    shell_kernel::cap_process(&[
        (Resource::RLIMIT_DATA, data),
        (Resource::RLIMIT_AS, data + ADDRESS_SPACE_SLACK),
    ])
}
