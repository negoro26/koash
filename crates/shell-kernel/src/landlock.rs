use std::ffi::CString;
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Component, Path, PathBuf};

use nix::libc;
use serde::{Deserialize, Serialize};
use shell_value::StructuredDiagnostic;

const LANDLOCK_CREATE_RULESET_VERSION: u32 = 1;
const LANDLOCK_RULE_PATH_BENEATH: u32 = 1;

const FS_EXECUTE: u64 = 1 << 0;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REMOVE_DIR: u64 = 1 << 4;
const FS_REMOVE_FILE: u64 = 1 << 5;
const FS_MAKE_CHAR: u64 = 1 << 6;
const FS_MAKE_DIR: u64 = 1 << 7;
const FS_MAKE_REG: u64 = 1 << 8;
const FS_MAKE_SOCK: u64 = 1 << 9;
const FS_MAKE_FIFO: u64 = 1 << 10;
const FS_MAKE_BLOCK: u64 = 1 << 11;
const FS_MAKE_SYM: u64 = 1 << 12;
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;

const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;

const FS_ALL_V1: u64 = FS_EXECUTE
    | FS_WRITE_FILE
    | FS_READ_FILE
    | FS_READ_DIR
    | FS_REMOVE_DIR
    | FS_REMOVE_FILE
    | FS_MAKE_CHAR
    | FS_MAKE_DIR
    | FS_MAKE_REG
    | FS_MAKE_SOCK
    | FS_MAKE_FIFO
    | FS_MAKE_BLOCK
    | FS_MAKE_SYM;

const FS_READ_EXEC_DIR: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
const FS_READ_EXEC_FILE: u64 = FS_EXECUTE | FS_READ_FILE;
const FS_WRITE_FILE_ONLY: u64 = FS_WRITE_FILE | FS_TRUNCATE;

#[repr(C)]
struct LandlockRulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
}

#[repr(C, packed)]
struct LandlockPathBeneathAttr {
    allowed_access: u64,
    parent_fd: libc::c_int,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum LandlockStatus {
    #[default]
    NotRequested,
    FullyEnforced,
    PartiallyEnforced,
    NotEnforced,
}

impl LandlockStatus {
    pub fn to_u8(self) -> u8 {
        match self {
            Self::NotRequested => 0,
            Self::FullyEnforced => 1,
            Self::PartiallyEnforced => 2,
            Self::NotEnforced => 3,
        }
    }

    pub fn from_u8(v: u8) -> Self {
        match v {
            1 => Self::FullyEnforced,
            2 => Self::PartiallyEnforced,
            3 => Self::NotEnforced,
            _ => Self::NotRequested,
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct SandboxPolicy {
    pub enabled: bool,
    pub writable_paths: Vec<PathBuf>,
    pub allow_network: bool,
    pub dry_run: bool,
}

pub fn probe_landlock_abi() -> Option<i32> {
    let ver = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            0usize,
            0usize,
            LANDLOCK_CREATE_RULESET_VERSION,
        )
    };
    (ver >= 1).then_some(ver as i32)
}

pub fn normalize_path(path: &Path) -> PathBuf {
    let mut missing = Vec::new();
    let mut base = path;
    loop {
        if let Ok(mut real) = base.canonicalize() {
            real.extend(missing.iter().rev());
            return real;
        }
        match (base.file_name(), base.parent()) {
            (Some(name), Some(parent)) => {
                missing.push(name);
                base = parent;
            }
            _ => break,
        }
    }
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl SandboxPolicy {
    pub fn check_write(&self, target: &Path) -> Result<(), StructuredDiagnostic> {
        if !self.enabled {
            return Ok(());
        }
        if self.dry_run {
            return Err(StructuredDiagnostic::new(
                "E_POLICY",
                format!("write to `{}` blocked in dry_run mode", target.display()),
                None,
                None,
            ));
        }
        if self.writable_paths.is_empty() {
            return Ok(());
        }
        let norm_target = normalize_path(target);
        let allowed = self
            .writable_paths
            .iter()
            .any(|p| norm_target.starts_with(normalize_path(p)));
        if allowed {
            Ok(())
        } else {
            Err(StructuredDiagnostic::new(
                "E_POLICY",
                format!(
                    "write to `{}` outside writable_paths",
                    norm_target.display()
                ),
                None,
                None,
            ))
        }
    }

    pub fn build_ruleset(&self) -> (Option<OwnedFd>, LandlockStatus) {
        if !self.enabled {
            return (None, LandlockStatus::NotRequested);
        }
        let Some(abi) = probe_landlock_abi() else {
            return (None, LandlockStatus::NotEnforced);
        };
        let mut handled_fs = FS_ALL_V1;
        if abi >= 2 {
            handled_fs |= FS_REFER;
        }
        if abi >= 3 {
            handled_fs |= FS_TRUNCATE;
        }
        let restrict_net = !self.allow_network && abi >= 4;
        let handled_net = if restrict_net {
            NET_BIND_TCP | NET_CONNECT_TCP
        } else {
            0
        };
        let attr = LandlockRulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: handled_net,
        };
        let attr_size = if abi >= 4 {
            std::mem::size_of::<LandlockRulesetAttr>()
        } else {
            std::mem::size_of::<u64>()
        };
        let raw_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &attr as *const LandlockRulesetAttr,
                attr_size,
                0u32,
            )
        };
        if raw_fd < 0 {
            return (None, LandlockStatus::NotEnforced);
        }
        let ruleset = unsafe { OwnedFd::from_raw_fd(raw_fd as libc::c_int) };
        let restrict_writes = self.dry_run || !self.writable_paths.is_empty();
        let root_access = if restrict_writes {
            FS_READ_EXEC_DIR & handled_fs
        } else {
            handled_fs
        };
        if !add_path_rule(
            raw_fd as libc::c_int,
            Path::new("/"),
            root_access,
            handled_fs,
        ) {
            return (None, LandlockStatus::NotEnforced);
        }
        if restrict_writes {
            let _ = add_path_rule(
                raw_fd as libc::c_int,
                Path::new("/dev/null"),
                (FS_READ_EXEC_FILE | FS_WRITE_FILE_ONLY) & handled_fs,
                handled_fs,
            );
            if !self.dry_run {
                for path in &self.writable_paths {
                    let _ = add_path_rule(raw_fd as libc::c_int, path, handled_fs, handled_fs);
                }
            }
        }
        let status = if !self.allow_network && !restrict_net {
            LandlockStatus::PartiallyEnforced
        } else {
            LandlockStatus::FullyEnforced
        };
        (Some(ruleset), status)
    }
}

fn add_path_rule(ruleset_fd: libc::c_int, path: &Path, desired: u64, handled_fs: u64) -> bool {
    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    let fd = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    if fd < 0 {
        return false;
    }
    let parent = unsafe { OwnedFd::from_raw_fd(fd) };
    let allowed = if meta.is_dir() {
        desired & handled_fs
    } else {
        desired & (FS_READ_EXEC_FILE | FS_WRITE_FILE_ONLY) & handled_fs
    };
    if allowed == 0 {
        return true;
    }
    let attr = LandlockPathBeneathAttr {
        allowed_access: allowed,
        parent_fd: fd,
    };
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset_fd,
            LANDLOCK_RULE_PATH_BENEATH,
            &attr as *const LandlockPathBeneathAttr,
            0u32,
        )
    };
    drop(parent);
    rc == 0
}
