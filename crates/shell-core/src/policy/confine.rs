use std::ffi::{OsStr, OsString};
use std::fs::{File, FileTimes, Metadata, Permissions};
use std::io;
use std::os::fd::{AsFd, AsRawFd, BorrowedFd, IntoRawFd, OwnedFd, RawFd};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::PermissionsExt;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::value::{Code, StructuredDiagnostic};
use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{OFlag, OpenHow, ResolveFlag, openat};
use nix::sys::stat::{FchmodatFlags, Mode, UtimensatFlags, fchmodat, mkdirat, utimensat};
use nix::sys::time::TimeSpec;
use nix::unistd::{UnlinkatFlags, symlinkat, unlinkat};

use super::landlock::{SandboxPolicy, open_at, open_at2, resolved};

pub fn discards_output(path: &Path) -> bool {
    path == Path::new("/dev/null")
}

fn policy_error(message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Policy, message, None, None)
}

fn open_dir_no_symlinks(path: &Path) -> Result<OwnedFd, StructuredDiagnostic> {
    let how = OpenHow::new()
        .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
        .resolve(ResolveFlag::RESOLVE_NO_SYMLINKS | ResolveFlag::RESOLVE_NO_MAGICLINKS);
    open_at2(None, path, how)
        .map_err(|e| policy_error(format!("writable root `{}`: {}", path.display(), e.desc())))
}

/// The path the kernel knows for an open descriptor.
pub(crate) fn fd_path(fd: &impl AsRawFd) -> Option<PathBuf> {
    std::fs::read_link(format!("/proc/self/fd/{}", fd.as_raw_fd())).ok()
}

fn rooted(policy: &SandboxPolicy, origin: &Path) -> Result<SandboxPolicy, StructuredDiagnostic> {
    let Some(roots) = policy.write_access.roots() else {
        return Ok(policy.clone());
    };
    let resolved = roots
        .iter()
        .map(|path| {
            let root = origin.join(path);
            root.canonicalize().map_err(|e| {
                policy_error(format!(
                    "writable path `{}` cannot be resolved: {e}",
                    root.display()
                ))
            })
        })
        .collect::<Result<Vec<_>, _>>()?;
    Ok(SandboxPolicy {
        write_access: resolved.into(),
        ..policy.clone()
    })
}

fn select_for_narrow(
    ceiling: &WriteRoots,
    abs: &Path,
) -> Result<(usize, PathBuf), StructuredDiagnostic> {
    let by_prefix = |candidate: &Path| {
        ceiling.roots.iter().enumerate().find_map(|(index, root)| {
            [&root.real, &root.given]
                .into_iter()
                .find_map(|base| candidate.strip_prefix(base).ok())
                .map(|rel| (index, rel.to_path_buf()))
        })
    };
    if let Some(hit) = by_prefix(abs) {
        return Ok(hit);
    }
    let canonical = abs.canonicalize().map_err(|e| {
        policy_error(format!(
            "writable path `{}` cannot be resolved: {e}",
            abs.display()
        ))
    })?;
    by_prefix(&canonical).ok_or_else(|| {
        policy_error(format!(
            "writable path `{}` is outside the session's policy",
            abs.display()
        ))
    })
}

fn open_beneath_ceiling(
    ceiling: &WriteRoots,
    origin: &Path,
    paths: &[PathBuf],
) -> Result<(Vec<PathBuf>, WriteRoots), StructuredDiagnostic> {
    let how = OpenHow::new()
        .flags(OFlag::O_PATH | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC)
        .resolve(ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_MAGICLINKS);
    let mut resolved_paths = Vec::with_capacity(paths.len());
    let mut roots = Vec::with_capacity(paths.len());
    for path in paths {
        let abs = origin.join(path);
        let (index, rel) = select_for_narrow(ceiling, &abs)?;
        let fd = open_at2(
            Some(ceiling.roots[index].fd.as_fd()),
            dot_if_empty(&rel),
            how,
        )
        .map_err(|errno| {
            if errno == Errno::EXDEV {
                policy_error(format!(
                    "writable path `{}` is outside the session's policy",
                    abs.display()
                ))
            } else {
                policy_error(format!(
                    "writable path `{}` cannot be resolved: {}",
                    abs.display(),
                    errno.desc()
                ))
            }
        })?;
        let real = fd_path(&fd).unwrap_or_else(|| abs.clone());
        resolved_paths.push(real.clone());
        roots.push(Root {
            given: abs,
            real,
            fd,
        });
    }
    Ok((resolved_paths, WriteRoots { roots }))
}

/// A policy together with the directories it lets commands write to, held open.
#[derive(Debug, Clone)]
pub struct Confinement {
    policy: SandboxPolicy,
    roots: Option<Arc<WriteRoots>>,
}

impl Default for Confinement {
    fn default() -> Self {
        Self::unbounded()
    }
}

impl Confinement {
    pub fn unbounded() -> Self {
        Self {
            policy: SandboxPolicy::default(),
            roots: None,
        }
    }

    pub fn deny_all() -> Self {
        Self {
            policy: SandboxPolicy::deny_all(),
            roots: None,
        }
    }

    pub fn policy(&self) -> &SandboxPolicy {
        &self.policy
    }

    pub fn roots(&self) -> Option<&Arc<WriteRoots>> {
        self.roots.as_ref()
    }

    pub fn pin(request: &SandboxPolicy, origin: &Path) -> Result<Self, StructuredDiagnostic> {
        let policy = rooted(request, origin)?;
        let roots = match policy.write_access.roots() {
            Some(paths) => Some(Arc::new(WriteRoots::open(paths)?)),
            None => None,
        };
        Ok(Self { policy, roots })
    }

    pub fn pin_under(
        floor: &SandboxPolicy,
        request: Option<&SandboxPolicy>,
        origin: &Path,
    ) -> Result<Self, StructuredDiagnostic> {
        Self::pin(floor, origin)?.narrow(request, origin)
    }

    fn write_roots(&self) -> Result<Option<&Arc<WriteRoots>>, StructuredDiagnostic> {
        if self.policy.dry_run || !self.policy.write_access.is_restricted() {
            return Ok(None);
        }
        self.roots
            .as_ref()
            .map(Some)
            .ok_or_else(|| policy_error("session policy has no held writable roots".to_string()))
    }

    pub fn gate(&self) -> Result<Gate, StructuredDiagnostic> {
        if self.policy.dry_run {
            return Ok(Gate::Dry);
        }
        let roots = self.write_roots()?.cloned();
        Ok(roots.map_or(Gate::Open, Gate::Roots))
    }

    pub(crate) fn ruleset(&self) -> Result<Option<OwnedFd>, StructuredDiagnostic> {
        self.policy.ruleset(self.write_roots()?.map(Arc::as_ref))
    }

    pub fn narrow(
        &self,
        request: Option<&SandboxPolicy>,
        origin: &Path,
    ) -> Result<Self, StructuredDiagnostic> {
        let Some(request) = request else {
            return Ok(Self {
                policy: self.policy.clone(),
                roots: if self.policy.dry_run {
                    None
                } else {
                    self.roots.clone()
                },
            });
        };
        let ceiling = &self.policy;
        let dry_run = ceiling.dry_run || request.dry_run;
        let allow_network = ceiling.allow_network && request.allow_network;
        let Some(wanted) = request.write_access.roots() else {
            return Ok(Self {
                policy: SandboxPolicy {
                    allow_network,
                    dry_run,
                    write_access: ceiling.write_access.clone(),
                },
                roots: if dry_run { None } else { self.roots.clone() },
            });
        };
        let bounded = !ceiling.dry_run && ceiling.write_access.is_restricted();
        if bounded {
            let ceiling_roots = self.roots.as_ref().ok_or_else(|| {
                policy_error("session ceiling has no held writable roots".to_string())
            })?;
            let (paths, roots) = open_beneath_ceiling(ceiling_roots, origin, wanted)?;
            Ok(Self {
                policy: SandboxPolicy {
                    allow_network,
                    dry_run,
                    write_access: paths.into(),
                },
                roots: if dry_run { None } else { Some(Arc::new(roots)) },
            })
        } else {
            let write_access = rooted(request, origin)?.write_access;
            let roots = match write_access.roots() {
                Some(paths) if !dry_run => Some(Arc::new(WriteRoots::open(paths)?)),
                _ => None,
            };
            Ok(Self {
                policy: SandboxPolicy {
                    allow_network,
                    dry_run,
                    write_access,
                },
                roots,
            })
        }
    }
}

#[derive(Debug)]
struct Root {
    given: PathBuf,
    real: PathBuf,
    fd: OwnedFd,
}

#[derive(Debug)]
pub struct WriteRoots {
    roots: Vec<Root>,
}

impl WriteRoots {
    pub(crate) fn open(paths: &[PathBuf]) -> Result<Self, StructuredDiagnostic> {
        let roots = paths
            .iter()
            .map(|path| {
                let fd = open_dir_no_symlinks(path)?;
                let real = fd_path(&fd).unwrap_or_else(|| path.clone());
                Ok(Root {
                    given: path.clone(),
                    real,
                    fd,
                })
            })
            .collect::<Result<Vec<_>, StructuredDiagnostic>>()?;
        Ok(Self { roots })
    }

    pub(crate) fn fds(&self) -> impl Iterator<Item = BorrowedFd<'_>> {
        use std::os::fd::AsFd;
        self.roots.iter().map(|root| root.fd.as_fd())
    }

    fn select(&self, path: &Path) -> Option<(usize, PathBuf)> {
        let by_prefix = |path: &Path| {
            self.roots.iter().enumerate().find_map(|(index, root)| {
                [&root.given, &root.real]
                    .into_iter()
                    .find_map(|base| path.strip_prefix(base).ok())
                    .map(|rel| (index, rel.to_path_buf()))
            })
        };
        if let Some(hit) = by_prefix(path) {
            return Some(hit);
        }
        let abs = if path.is_absolute() {
            path.to_path_buf()
        } else {
            std::env::current_dir().ok()?.join(path)
        };
        let parent_resolved = match (abs.parent(), abs.file_name()) {
            (Some(parent), Some(name)) => resolved(parent)?.join(name),
            _ => resolved(&abs)?,
        };
        by_prefix(&parent_resolved)
    }
}

#[derive(Debug, Clone)]
pub enum Gate {
    Open,
    Dry,
    Roots(Arc<WriteRoots>),
}

impl Gate {
    pub fn is_confined(&self) -> bool {
        !matches!(self, Self::Open)
    }

    pub fn output(&self, path: &Path) -> Result<Place, StructuredDiagnostic> {
        match self {
            Self::Roots(_) if discards_output(path) => Self::Open.at(path),
            _ => self.at(path),
        }
    }

    pub fn at(&self, path: &Path) -> Result<Place, StructuredDiagnostic> {
        match self {
            Self::Open => Ok(Place {
                base: Base::Process,
                rel: path.to_path_buf(),
            }),
            Self::Dry => Err(policy_error(format!(
                "write to `{}` blocked in dry_run mode",
                path.display()
            ))),
            Self::Roots(roots) => {
                let (index, rel) = roots.select(path).ok_or_else(|| {
                    policy_error(format!(
                        "write to `{}` outside writable_paths",
                        path.display()
                    ))
                })?;
                Ok(Place {
                    base: Base::Root(Arc::clone(roots), index),
                    rel,
                })
            }
        }
    }
}

#[derive(Debug, Clone)]
enum Base {
    Process,
    Root(Arc<WriteRoots>, usize),
}

#[derive(Debug, Clone)]
pub struct Place {
    base: Base,
    rel: PathBuf,
}

fn dot_if_empty(path: &Path) -> &Path {
    if path.as_os_str().is_empty() {
        Path::new(".")
    } else {
        path
    }
}

fn escaped(errno: Errno) -> io::Error {
    if errno == Errno::EXDEV {
        io::Error::new(
            io::ErrorKind::PermissionDenied,
            "path leaves writable_paths",
        )
    } else {
        errno.into()
    }
}

impl Place {
    fn descriptor(&self, rel: &Path, flags: OFlag, mode: u32) -> io::Result<OwnedFd> {
        let flags = flags | OFlag::O_CLOEXEC;
        let mode = Mode::from_bits_truncate(mode & 0o7777);
        match &self.base {
            Base::Process => open_at(None, dot_if_empty(rel), flags, mode).map_err(io::Error::from),
            Base::Root(roots, index) => {
                let how = OpenHow::new()
                    .flags(flags)
                    .mode(mode)
                    .resolve(ResolveFlag::RESOLVE_BENEATH | ResolveFlag::RESOLVE_NO_MAGICLINKS);
                open_at2(Some(roots.roots[*index].fd.as_fd()), dot_if_empty(rel), how)
                    .map_err(escaped)
            }
        }
    }

    pub fn join(&self, name: impl AsRef<Path>) -> Self {
        Self {
            base: self.base.clone(),
            rel: self.rel.join(name),
        }
    }

    pub fn open(&self, flags: OFlag, mode: u32) -> io::Result<File> {
        self.descriptor(&self.rel, flags, mode).map(File::from)
    }

    pub fn metadata(&self, follow: bool) -> io::Result<Metadata> {
        match self.base {
            Base::Process if follow => std::fs::metadata(&self.rel),
            Base::Process => std::fs::symlink_metadata(&self.rel),
            Base::Root(..) => {
                let nofollow = if follow {
                    OFlag::empty()
                } else {
                    OFlag::O_NOFOLLOW
                };
                self.open(OFlag::O_PATH | nofollow, 0)?.metadata()
            }
        }
    }

    pub fn is_dir(&self) -> bool {
        self.metadata(true).is_ok_and(|m| m.is_dir())
    }

    fn split(&self) -> io::Result<(OwnedFd, OsString)> {
        let invalid = || io::Error::from(Errno::EINVAL);
        let name = self.rel.file_name().ok_or_else(invalid)?.to_os_string();
        let parent = self.rel.parent().unwrap_or(Path::new("."));
        let fd = self.descriptor(parent, OFlag::O_PATH | OFlag::O_DIRECTORY, 0)?;
        Ok((fd, name))
    }

    pub fn parent(&self) -> Option<Self> {
        self.rel
            .parent()
            .filter(|up| !up.as_os_str().is_empty())
            .map(|up| Self {
                base: self.base.clone(),
                rel: up.to_path_buf(),
            })
    }

    /// Another name in the same directory.
    pub(crate) fn sibling(&self, name: impl AsRef<Path>) -> Self {
        Self {
            base: self.base.clone(),
            rel: self.rel.with_file_name(name.as_ref()),
        }
    }

    pub fn mkdir(&self, mode: u32) -> io::Result<()> {
        if self.rel.file_name().is_none() {
            self.descriptor(&self.rel, OFlag::O_PATH | OFlag::O_DIRECTORY, 0)?;
            return Err(Errno::EEXIST.into());
        }
        let (dir, name) = self.split()?;
        mkdirat(
            Some(dir.as_raw_fd()),
            Path::new(&name),
            Mode::from_bits_truncate(mode & 0o7777),
        )
        .map_err(io::Error::from)
    }

    fn mkdir_existing_ok(&self, mode: u32) -> io::Result<()> {
        match self.mkdir(mode) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists && self.is_dir() => Ok(()),
            other => other,
        }
    }

    pub fn mkdir_all(&self, mode: u32) -> io::Result<()> {
        match self.mkdir_existing_ok(mode) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                let Some(parent) = self.parent() else {
                    return Err(e);
                };
                parent.mkdir_all(mode)?;
                self.mkdir_existing_ok(mode)
            }
            other => other,
        }
    }

    pub fn unlink(&self) -> io::Result<()> {
        let (dir, name) = self.split()?;
        unlinkat(
            Some(dir.as_raw_fd()),
            Path::new(&name),
            UnlinkatFlags::NoRemoveDir,
        )
        .map_err(io::Error::from)
    }

    pub fn rmdir(&self) -> io::Result<()> {
        let (dir, name) = self.split()?;
        unlinkat(
            Some(dir.as_raw_fd()),
            Path::new(&name),
            UnlinkatFlags::RemoveDir,
        )
        .map_err(io::Error::from)
    }

    pub fn symlink(&self, target: &Path) -> io::Result<()> {
        let (dir, name) = self.split()?;
        symlinkat(target, Some(dir.as_raw_fd()), Path::new(&name)).map_err(io::Error::from)
    }

    pub fn rename_to(&self, to: &Self) -> io::Result<()> {
        let (from_dir, from_name) = self.split()?;
        let (to_dir, to_name) = to.split()?;
        nix::fcntl::renameat(
            Some(from_dir.as_raw_fd()),
            Path::new(&from_name),
            Some(to_dir.as_raw_fd()),
            Path::new(&to_name),
        )
        .map_err(io::Error::from)
    }

    fn directory_itself(&self) -> io::Result<File> {
        self.open(OFlag::O_RDONLY | OFlag::O_DIRECTORY, 0)
    }

    #[expect(
        clippy::disallowed_methods,
        reason = "Base::Process is the unconfined session, which has no root fd to resolve beneath"
    )]
    pub fn chmod(&self, mode: u32) -> io::Result<()> {
        if matches!(self.base, Base::Process) {
            return std::fs::set_permissions(&self.rel, Permissions::from_mode(mode));
        }
        if self.rel.file_name().is_none() {
            return self
                .directory_itself()?
                .set_permissions(Permissions::from_mode(mode));
        }
        let (dir, name) = self.split()?;
        fchmodat(
            Some(dir.as_raw_fd()),
            Path::new(&name),
            Mode::from_bits_truncate(mode & 0o7777),
            FchmodatFlags::NoFollowSymlink,
        )
        .map_err(io::Error::from)
    }

    pub fn set_times(&self, accessed: SystemTime, modified: SystemTime) -> io::Result<()> {
        let times = FileTimes::new()
            .set_accessed(accessed)
            .set_modified(modified);
        if matches!(self.base, Base::Process) {
            return File::open(&self.rel)?.set_times(times);
        }
        if self.rel.file_name().is_none() {
            return self.directory_itself()?.set_times(times);
        }
        let (dir, name) = self.split()?;
        let stamp = |t: SystemTime| {
            let since = t.duration_since(UNIX_EPOCH).unwrap_or_default();
            TimeSpec::new(since.as_secs() as _, since.subsec_nanos() as _)
        };
        utimensat(
            Some(dir.as_raw_fd()),
            Path::new(&name),
            &stamp(accessed),
            &stamp(modified),
            UtimensatFlags::NoFollowSymlink,
        )
        .map_err(io::Error::from)
    }

    fn open_dir(&self) -> io::Result<Dir> {
        let fd = self.descriptor(
            &self.rel,
            OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW,
            0,
        )?;
        Dir::from_fd(fd.into_raw_fd()).map_err(io::Error::from)
    }

    pub fn remove_tree(&self, shown: &Path, visit: &mut dyn FnMut(Removal<'_>)) -> bool {
        let mut dir = match self.open_dir() {
            Ok(dir) => dir,
            Err(error) => {
                visit(Removal::Failed { path: shown, error });
                return false;
            }
        };
        let emptied = empty_dir(&mut dir, shown, visit);
        drop(dir);
        emptied && finish(self.rmdir(), shown, true, visit)
    }
}

pub enum Removal<'a> {
    Removed { path: &'a Path, dir: bool },
    Failed { path: &'a Path, error: io::Error },
}

fn finish(
    result: io::Result<()>,
    path: &Path,
    dir: bool,
    visit: &mut dyn FnMut(Removal<'_>),
) -> bool {
    match result {
        Ok(()) => {
            visit(Removal::Removed { path, dir });
            true
        }
        Err(error) => {
            visit(Removal::Failed { path, error });
            false
        }
    }
}

fn empty_dir(dir: &mut Dir, shown: &Path, visit: &mut dyn FnMut(Removal<'_>)) -> bool {
    let fd = dir.as_raw_fd();
    let mut ok = true;
    let mut names = Vec::new();
    for entry in dir.iter() {
        match entry {
            Ok(entry) => {
                let name = OsStr::from_bytes(entry.file_name().to_bytes());
                if name != "." && name != ".." {
                    names.push(name.to_os_string());
                }
            }
            Err(e) => {
                ok = false;
                visit(Removal::Failed {
                    path: shown,
                    error: e.into(),
                });
            }
        }
    }
    for name in names {
        let path = shown.join(&name);
        match unlinkat(Some(fd), Path::new(&name), UnlinkatFlags::NoRemoveDir) {
            Ok(()) => visit(Removal::Removed {
                path: &path,
                dir: false,
            }),
            Err(Errno::EISDIR) => ok &= remove_child_dir(fd, &name, &path, visit),
            Err(e) => {
                ok = false;
                visit(Removal::Failed {
                    path: &path,
                    error: e.into(),
                });
            }
        }
    }
    ok
}

fn remove_child_dir(
    parent: RawFd,
    name: &OsStr,
    path: &Path,
    visit: &mut dyn FnMut(Removal<'_>),
) -> bool {
    let flags = OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_NOFOLLOW | OFlag::O_CLOEXEC;
    let opened = openat(Some(parent), Path::new(name), flags, Mode::empty()).and_then(Dir::from_fd);
    let mut dir = match opened {
        Ok(dir) => dir,
        Err(e) => {
            visit(Removal::Failed {
                path,
                error: e.into(),
            });
            return false;
        }
    };
    let emptied = empty_dir(&mut dir, path, visit);
    drop(dir);
    emptied
        && finish(
            unlinkat(Some(parent), Path::new(name), UnlinkatFlags::RemoveDir)
                .map_err(io::Error::from),
            path,
            true,
            visit,
        )
}
