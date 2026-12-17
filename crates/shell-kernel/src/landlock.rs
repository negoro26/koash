use std::collections::VecDeque;
use std::ffi::{CString, OsString};
use std::os::fd::{FromRawFd, OwnedFd};
use std::os::unix::ffi::OsStrExt;
use std::path::{Path, PathBuf};

use nix::libc;
use serde::{Deserialize, Serialize};
use shell_value::{Code, StructuredDiagnostic};

const CREATE_RULESET_VERSION: u32 = 1;
const RULE_PATH_BENEATH: u32 = 1;

const FS_EXECUTE: u64 = 1 << 0;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;
const FS_RESOLVE_UNIX: u64 = 1 << 16;
const FS_V1: u64 = (1 << 13) - 1;

const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;

const READ_EXEC: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
const WRITE_ONLY: u64 = FS_WRITE_FILE | FS_TRUNCATE;
const MAX_SYMLINKS: usize = 40;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
}

#[repr(C, packed)]
struct PathBeneathAttr {
    allowed_access: u64,
    parent_fd: libc::c_int,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum LandlockStatus {
    #[default]
    NotRequested,
    FullyEnforced,
    PartiallyEnforced,
    NotEnforced,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxPolicy {
    #[serde(default = "allow")]
    pub allow_network: bool,
    #[serde(default)]
    pub writable_paths: Vec<PathBuf>,
    #[serde(default)]
    pub dry_run: bool,
}

fn allow() -> bool {
    true
}

impl Default for SandboxPolicy {
    fn default() -> Self {
        Self {
            allow_network: true,
            writable_paths: Vec::new(),
            dry_run: false,
        }
    }
}

pub fn probe_landlock_abi() -> Option<i32> {
    // SAFETY: the version query takes no pointers.
    let version = unsafe {
        libc::syscall(
            libc::SYS_landlock_create_ruleset,
            0usize,
            0usize,
            CREATE_RULESET_VERSION,
        )
    };
    (version >= 1).then_some(version as i32)
}

fn own(raw: libc::c_long) -> Option<OwnedFd> {
    // SAFETY: a non-negative return from these calls is a fresh descriptor that nothing else owns.
    (raw >= 0).then(|| unsafe { OwnedFd::from_raw_fd(raw as libc::c_int) })
}

fn components_of(path: &Path) -> impl DoubleEndedIterator<Item = OsString> {
    path.components().map(|c| c.as_os_str().to_os_string())
}

fn resolved(path: &Path) -> Option<PathBuf> {
    let mut pending: VecDeque<OsString> = components_of(path).collect();
    let mut current = PathBuf::new();
    let mut links = 0;
    while let Some(part) = pending.pop_front() {
        if part == "/" {
            current.clear();
            current.push("/");
        } else if part == ".." {
            current.pop();
        } else if part != "." {
            current.push(&part);
            let Ok(target) = std::fs::read_link(&current) else {
                continue;
            };
            links += 1;
            if links > MAX_SYMLINKS {
                return None;
            }
            if target.is_absolute() {
                current.clear();
                current.push("/");
            } else {
                current.pop();
            }
            for part in components_of(&target).rev() {
                pending.push_front(part);
            }
        }
    }
    Some(current)
}

impl SandboxPolicy {
    pub fn restricted(&self) -> bool {
        self.dry_run || !self.allow_network || !self.writable_paths.is_empty()
    }

    pub fn permits_write(&self, target: &Path) -> bool {
        if self.dry_run {
            return false;
        }
        if self.writable_paths.is_empty() {
            return true;
        }
        let Some(target) = resolved(target) else {
            return false;
        };
        self.writable_paths
            .iter()
            .filter_map(|root| resolved(root))
            .any(|root| target.starts_with(root))
    }

    pub fn check_write(&self, target: &Path) -> Result<(), StructuredDiagnostic> {
        if self.permits_write(target) {
            return Ok(());
        }
        let message = if self.dry_run {
            format!("write to `{}` blocked in dry_run mode", target.display())
        } else {
            format!("write to `{}` outside writable_paths", target.display())
        };
        Err(StructuredDiagnostic::new(Code::Policy, message, None, None))
    }

    pub fn build_ruleset(&self) -> (Option<OwnedFd>, LandlockStatus) {
        if !self.restricted() {
            return (None, LandlockStatus::NotRequested);
        }
        let Some(abi) = probe_landlock_abi() else {
            return (None, LandlockStatus::NotEnforced);
        };
        let mut handled_fs = FS_V1;
        if abi >= 2 {
            handled_fs |= FS_REFER;
        }
        if abi >= 3 {
            handled_fs |= FS_TRUNCATE;
        }
        if abi >= 9 {
            handled_fs |= FS_RESOLVE_UNIX;
        }
        let restrict_net = !self.allow_network && abi >= 4;
        let attr = RulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: if restrict_net {
                NET_BIND_TCP | NET_CONNECT_TCP
            } else {
                0
            },
        };
        let attr_size = if abi >= 4 {
            size_of::<RulesetAttr>()
        } else {
            size_of::<u64>()
        };
        // SAFETY: attr outlives the call and attr_size does not exceed its size.
        let raw_fd = unsafe {
            libc::syscall(
                libc::SYS_landlock_create_ruleset,
                &raw const attr,
                attr_size,
                0u32,
            )
        };
        let Some(ruleset) = own(raw_fd) else {
            return (None, LandlockStatus::NotEnforced);
        };
        let confine_writes = self.dry_run || !self.writable_paths.is_empty();
        let rules: Vec<(&Path, u64)> = if confine_writes {
            let mut rules = vec![
                (Path::new("/"), READ_EXEC),
                (Path::new("/dev/null"), READ_EXEC | WRITE_ONLY),
            ];
            if !self.dry_run {
                rules.extend(
                    self.writable_paths
                        .iter()
                        .map(|p| (p.as_path(), handled_fs)),
                );
            }
            rules
        } else {
            vec![(Path::new("/"), handled_fs)]
        };
        for (index, (path, access)) in rules.into_iter().enumerate() {
            if !add_rule(
                &ruleset,
                path,
                access & handled_fs & !FS_RESOLVE_UNIX,
                handled_fs,
            ) && index == 0
            {
                return (None, LandlockStatus::NotEnforced);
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

fn add_rule(ruleset: &OwnedFd, path: &Path, desired: u64, handled_fs: u64) -> bool {
    use std::os::fd::AsRawFd;

    let Ok(meta) = std::fs::metadata(path) else {
        return false;
    };
    let Ok(c_path) = CString::new(path.as_os_str().as_bytes()) else {
        return false;
    };
    // SAFETY: c_path is a valid NUL-terminated string.
    let raw = unsafe { libc::open(c_path.as_ptr(), libc::O_PATH | libc::O_CLOEXEC) };
    let Some(parent) = own(raw.into()) else {
        return false;
    };
    let allowed = if meta.is_dir() {
        desired
    } else {
        desired & (FS_EXECUTE | FS_READ_FILE | WRITE_ONLY) & handled_fs
    };
    if allowed == 0 {
        return true;
    }
    let attr = PathBeneathAttr {
        allowed_access: allowed,
        parent_fd: parent.as_raw_fd(),
    };
    // SAFETY: attr outlives the call and both descriptors are open.
    let rc = unsafe {
        libc::syscall(
            libc::SYS_landlock_add_rule,
            ruleset.as_raw_fd(),
            RULE_PATH_BENEATH,
            &raw const attr,
            0u32,
        )
    };
    rc == 0
}
