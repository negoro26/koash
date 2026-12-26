use std::collections::VecDeque;
use std::ffi::OsString;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, FromRawFd, OwnedFd};
use std::path::{Path, PathBuf};

use crate::policy::write_access::WriteAccess;
use crate::value::{Code, StructuredDiagnostic};
use nix::fcntl::{OFlag, OpenHow, openat, openat2};
use nix::libc;
use nix::sys::stat::Mode;
use serde::{Deserialize, Serialize};

use super::confine::WriteRoots;

const CREATE_RULESET_VERSION: u32 = 1;
const RULE_PATH_BENEATH: u32 = 1;

const FS_EXECUTE: u64 = 1 << 0;
const FS_WRITE_FILE: u64 = 1 << 1;
const FS_READ_FILE: u64 = 1 << 2;
const FS_READ_DIR: u64 = 1 << 3;
const FS_REFER: u64 = 1 << 13;
const FS_TRUNCATE: u64 = 1 << 14;
const FS_IOCTL_DEV: u64 = 1 << 15;
const FS_RESOLVE_UNIX: u64 = 1 << 16;
const FS_V1: u64 = (1 << 13) - 1;

const NET_BIND_TCP: u64 = 1 << 0;
const NET_CONNECT_TCP: u64 = 1 << 1;

const READ_EXEC: u64 = FS_EXECUTE | FS_READ_FILE | FS_READ_DIR;
const WRITE_ONLY: u64 = FS_WRITE_FILE | FS_TRUNCATE;
const SCOPE_ABSTRACT_UNIX_SOCKET: u64 = 1 << 0;
const SCOPE_SIGNAL: u64 = 1 << 1;

const ABI_WRITE_ROOTS: i32 = 1;
const ABI_TRUNCATE: i32 = 3;
const ABI_NETWORK: i32 = 4;
const ABI_IOCTL_DEV: i32 = 5;
const ABI_SCOPES: i32 = 6;
const ABI_RESOLVE_UNIX: i32 = 9;
const MAX_SYMLINKS: usize = 40;

#[repr(C)]
struct RulesetAttr {
    handled_access_fs: u64,
    handled_access_net: u64,
    scoped: u64,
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
    NotEnforced,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SandboxPolicy {
    #[serde(default = "allow")]
    pub allow_network: bool,
    #[serde(default, rename = "writable_paths")]
    pub write_access: WriteAccess,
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
            write_access: WriteAccess::Unrestricted,
            dry_run: false,
        }
    }
}

pub const ABI_MAX_ENV: &str = "KOA_LANDLOCK_ABI_MAX";

fn probe_raw_landlock_abi() -> Option<i32> {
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

fn cap_abi(probed: Option<i32>, raw_max: Option<&std::ffi::OsStr>) -> Option<i32> {
    let max = raw_max
        .and_then(|v| v.to_str())
        .and_then(|s| s.parse::<i32>().ok());
    match (probed, max) {
        (Some(_), Some(m)) if m <= 0 => None,
        (Some(p), Some(m)) => Some(p.min(m)),
        _ => probed,
    }
}

pub fn probe_landlock_abi() -> Option<i32> {
    cap_abi(
        probe_raw_landlock_abi(),
        std::env::var_os(ABI_MAX_ENV).as_deref(),
    )
}

pub(crate) fn open_at(
    dir: Option<BorrowedFd<'_>>,
    path: &Path,
    flags: OFlag,
    mode: Mode,
) -> nix::Result<OwnedFd> {
    let fd = openat(dir.map(|dir| dir.as_raw_fd()), path, flags, mode)?;
    // SAFETY: the descriptor this open just returned is fresh and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

pub(crate) fn open_at2(
    dir: Option<BorrowedFd<'_>>,
    path: &Path,
    how: OpenHow,
) -> nix::Result<OwnedFd> {
    let dir = dir.map_or(libc::AT_FDCWD, |dir| dir.as_raw_fd());
    let fd = openat2(dir, path, how)?;
    // SAFETY: openat2 succeeded, so `fd` is a descriptor it just created and nothing else owns it.
    Ok(unsafe { OwnedFd::from_raw_fd(fd) })
}

fn components_of(path: &Path) -> impl DoubleEndedIterator<Item = OsString> {
    path.components().map(|c| c.as_os_str().to_os_string())
}

pub(super) fn resolved(path: &Path) -> Option<PathBuf> {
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
    pub fn deny_all() -> Self {
        Self {
            allow_network: false,
            write_access: WriteAccess::ReadOnly,
            dry_run: true,
        }
    }

    pub fn restricted(&self) -> bool {
        self.confines_writes() || !self.allow_network
    }

    pub fn same_write_scope(&self, other: &Self) -> bool {
        self.dry_run == other.dry_run && self.write_access == other.write_access
    }

    fn confines_writes(&self) -> bool {
        self.dry_run || self.write_access.is_restricted()
    }

    pub fn permits_write(&self, target: &Path) -> bool {
        if self.dry_run {
            return false;
        }
        let Some(roots) = self.write_access.roots() else {
            return true;
        };
        let Some(target) = resolved(target) else {
            return false;
        };
        roots
            .iter()
            .filter_map(|root| resolved(root))
            .any(|root| target.starts_with(root))
    }

    fn requirements(&self) -> Vec<(&'static str, i32)> {
        let mut needs = Vec::new();
        if self.confines_writes() {
            needs.push(("write confinement", ABI_WRITE_ROOTS));
            needs.push(("truncate confinement", ABI_TRUNCATE));
        }
        if !self.allow_network {
            needs.push(("allow_network: false", ABI_NETWORK));
        }
        needs
    }

    pub fn enforceable_at(&self, abi: Option<i32>) -> Result<(), String> {
        let have = abi.unwrap_or(0);
        let unmet: Vec<String> = self
            .requirements()
            .into_iter()
            .filter(|&(_, need)| have < need)
            .map(|(what, need)| format!("{what} needs Landlock ABI {need}"))
            .collect();
        if unmet.is_empty() {
            return Ok(());
        }
        let found = abi.map_or("no Landlock".to_string(), |v| format!("ABI {v}"));
        Err(format!(
            "this kernel cannot enforce the requested confinement ({found}): {}",
            unmet.join(", ")
        ))
    }

    pub fn enforceable(&self) -> Result<(), String> {
        self.enforceable_at(probe_landlock_abi())
    }

    pub fn landlock_status(&self) -> LandlockStatus {
        if !self.restricted() {
            LandlockStatus::NotRequested
        } else if self.enforceable().is_ok() {
            LandlockStatus::FullyEnforced
        } else {
            LandlockStatus::NotEnforced
        }
    }

    pub(crate) fn ruleset(
        &self,
        roots: Option<&WriteRoots>,
    ) -> Result<Option<OwnedFd>, StructuredDiagnostic> {
        self.ruleset_at(probe_landlock_abi(), roots)
    }

    pub(crate) fn ruleset_at(
        &self,
        abi: Option<i32>,
        roots: Option<&WriteRoots>,
    ) -> Result<Option<OwnedFd>, StructuredDiagnostic> {
        self.ruleset_with_leaves(abi, roots, &[])
    }

    pub fn ruleset_with_leaves(
        &self,
        abi: Option<i32>,
        roots: Option<&WriteRoots>,
        extra_leaves: &[PathBuf],
    ) -> Result<Option<OwnedFd>, StructuredDiagnostic> {
        if !self.restricted() {
            return Ok(None);
        }
        let refuse = |message: String| StructuredDiagnostic::new(Code::Policy, message, None, None);
        self.enforceable_at(abi).map_err(refuse)?;
        let abi = abi.unwrap_or(0);
        let mut handled_fs = FS_V1;
        if abi >= 2 {
            handled_fs |= FS_REFER;
        }
        if abi >= ABI_TRUNCATE {
            handled_fs |= FS_TRUNCATE;
        }
        if abi >= ABI_IOCTL_DEV {
            handled_fs |= FS_IOCTL_DEV;
        }
        if abi >= ABI_RESOLVE_UNIX {
            handled_fs |= FS_RESOLVE_UNIX;
        }
        let grantable = handled_fs & !FS_RESOLVE_UNIX;
        let attr = RulesetAttr {
            handled_access_fs: handled_fs,
            handled_access_net: if self.allow_network {
                0
            } else {
                NET_BIND_TCP | NET_CONNECT_TCP
            },
            scoped: if abi >= ABI_SCOPES {
                SCOPE_ABSTRACT_UNIX_SOCKET | SCOPE_SIGNAL
            } else {
                0
            },
        };
        let attr_size = match abi {
            ABI_SCOPES.. => size_of::<RulesetAttr>(),
            ABI_NETWORK.. => 2 * size_of::<u64>(),
            _ => size_of::<u64>(),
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
        if raw_fd < 0 {
            return Err(refuse(format!(
                "landlock_create_ruleset: {}",
                std::io::Error::last_os_error()
            )));
        }
        // SAFETY: a non-negative return is a fresh descriptor that nothing else owns.
        let ruleset = unsafe { OwnedFd::from_raw_fd(raw_fd as libc::c_int) };
        let add = |fd: BorrowedFd<'_>, label: &Path, access: u64| {
            add_rule(&ruleset, fd, access & handled_fs, handled_fs)
                .map_err(|e| refuse(format!("landlock rule for `{}`: {e}", label.display())))
        };
        if self.confines_writes() {
            add(
                open_path("/")?.as_fd(),
                Path::new("/"),
                READ_EXEC & grantable,
            )?;
            add(
                open_path("/dev/null")?.as_fd(),
                Path::new("/dev/null"),
                (READ_EXEC | WRITE_ONLY | FS_IOCTL_DEV) & grantable,
            )?;
            if !self.dry_run {
                for fd in roots.into_iter().flat_map(WriteRoots::fds) {
                    add(fd, Path::new("(writable root)"), grantable)?;
                }
            }
            for leaf in extra_leaves {
                let fd = open_leaf(leaf)?;
                add(fd.as_fd(), leaf, grantable)?;
            }
        } else {
            add(open_path("/")?.as_fd(), Path::new("/"), grantable)?;
        }
        Ok(Some(ruleset))
    }
}

fn open_path(path: &str) -> Result<OwnedFd, StructuredDiagnostic> {
    open_at(
        None,
        Path::new(path),
        OFlag::O_PATH | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| {
        StructuredDiagnostic::new(
            Code::Policy,
            format!("cannot open `{path}`: {e}"),
            None,
            None,
        )
    })
}

fn open_leaf(path: &Path) -> Result<OwnedFd, StructuredDiagnostic> {
    open_at(
        None,
        path,
        OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC,
        Mode::empty(),
    )
    .map_err(|e| {
        StructuredDiagnostic::new(
            Code::Policy,
            format!("cannot open `{}`: {e}", path.display()),
            None,
            None,
        )
    })
}

fn single_threaded() -> Result<(), StructuredDiagnostic> {
    let count = std::fs::read_dir("/proc/self/task")
        .map_err(|e| {
            StructuredDiagnostic::new(
                Code::Policy,
                format!("cannot inspect /proc/self/task: {e}"),
                None,
                None,
            )
        })?
        .count();
    if count != 1 {
        return Err(StructuredDiagnostic::new(
            Code::Policy,
            format!("cannot confine a multi-threaded process ({count} threads)"),
            None,
            None,
        ));
    }
    Ok(())
}

pub fn confine_process(ruleset: Option<&OwnedFd>) -> Result<bool, StructuredDiagnostic> {
    let Some(ruleset) = ruleset else {
        return Ok(false);
    };
    single_threaded()?;
    // SAFETY: both calls take only integers, so no memory is passed to the kernel; the borrowed
    // `ruleset` keeps its descriptor open until they return.
    let rc = unsafe {
        if libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0) != 0 {
            -1
        } else {
            libc::syscall(libc::SYS_landlock_restrict_self, ruleset.as_raw_fd(), 0u32)
        }
    };
    if rc != 0 {
        return Err(StructuredDiagnostic::new(
            Code::Policy,
            format!(
                "landlock_restrict_self: {}",
                std::io::Error::last_os_error()
            ),
            None,
            None,
        ));
    }
    Ok(probe_landlock_abi().is_some_and(|abi| abi >= ABI_SCOPES))
}

fn add_rule(
    ruleset: &OwnedFd,
    parent: BorrowedFd<'_>,
    desired: u64,
    handled_fs: u64,
) -> std::io::Result<()> {
    let is_dir = nix::sys::stat::fstat(parent.as_raw_fd())
        .map_err(std::io::Error::from)?
        .st_mode
        & libc::S_IFMT
        == libc::S_IFDIR;
    let allowed = if is_dir {
        desired
    } else {
        desired & (FS_EXECUTE | FS_READ_FILE | WRITE_ONLY | FS_IOCTL_DEV) & handled_fs
    };
    if allowed == 0 {
        return Ok(());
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
    if rc == 0 {
        Ok(())
    } else {
        Err(std::io::Error::last_os_error())
    }
}

#[cfg(test)]
#[path = "../../tests/unit/policy/landlock.rs"]
mod tests;
