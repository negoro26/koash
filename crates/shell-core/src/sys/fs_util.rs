use std::ffi::CStr;
use std::fs::File;
use std::io;
use std::io::IoSliceMut;
use std::os::fd::{AsFd, AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{AtFlags, FcntlArg, OFlag, fcntl};
use nix::sys::socket::{ControlMessageOwned, MsgFlags, recvmsg};
use nix::sys::stat::{Mode, SFlag, fchmod, fstat, fstatat, mkdirat};
use nix::unistd::{UnlinkatFlags, linkat, unlinkat};

use crate::policy::landlock::open_at;

const STRFTIME_BUFFER: usize = 128;
const FICLONERANGE: nix::libc::Ioctl = 0x4020_940D;
const PRIVATE_DIR: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;
const LEASE_FILE: &str = "lease.lock";

/// A directory with no lease file this young may still be under construction by its owner.
const LEASE_GRACE: Duration = Duration::from_secs(60);

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} {why}", path.display()),
    )
}

fn owned_by_us(uid: u32) -> bool {
    uid == nix::unistd::geteuid().as_raw()
}

pub fn receive_with_fd(
    socket: &impl AsRawFd,
    buf: &mut [u8],
) -> io::Result<(usize, Option<OwnedFd>)> {
    let mut space = nix::cmsg_space!(RawFd);
    let mut iov = [IoSliceMut::new(buf)];
    let message = recvmsg::<()>(
        socket.as_raw_fd(),
        &mut iov,
        Some(&mut space),
        MsgFlags::MSG_CMSG_CLOEXEC,
    )?;
    let received = message.bytes;
    let mut descriptors = message
        .cmsgs()?
        .filter_map(|cmsg| match cmsg {
            ControlMessageOwned::ScmRights(fds) => Some(fds),
            _ => None,
        })
        .flatten()
        // SAFETY: the kernel installed each SCM_RIGHTS number in this process during the `recvmsg`
        // above, and only this iterator sees them, so each gets exactly one owner.
        .map(|raw| unsafe { OwnedFd::from_raw_fd(raw) });
    Ok((received, descriptors.next()))
}

fn directory_flags() -> OFlag {
    OFlag::O_RDONLY | OFlag::O_DIRECTORY | OFlag::O_CLOEXEC
}

#[derive(Debug)]
pub(crate) struct DirFd(OwnedFd);

impl DirFd {
    pub(crate) fn open(path: &Path) -> io::Result<Self> {
        let path = if path.as_os_str().is_empty() {
            Path::new(".")
        } else {
            path
        };
        Ok(Self(open_at(None, path, directory_flags(), Mode::empty())?))
    }

    fn raw(&self) -> Option<RawFd> {
        Some(self.0.as_raw_fd())
    }

    pub(crate) fn child(&self, name: impl AsRef<Path>, create: bool) -> io::Result<Self> {
        let name = name.as_ref();
        if create {
            match mkdirat(self.raw(), name, Mode::from_bits_truncate(PRIVATE_DIR)) {
                Ok(()) | Err(Errno::EEXIST) => {}
                Err(e) => return Err(e.into()),
            }
        }
        let flags = directory_flags() | OFlag::O_NOFOLLOW;
        let fd =
            open_at(Some(self.0.as_fd()), name, flags, Mode::empty()).map_err(|e| match e {
                Errno::ELOOP | Errno::ENOTDIR => refused(name, "is not a real directory"),
                _ => e.into(),
            })?;
        let stat = fstat(fd.as_raw_fd())?;
        if !owned_by_us(stat.st_uid) {
            return Err(refused(name, "is owned by another user"));
        }
        if stat.st_mode & 0o077 != 0 {
            fchmod(fd.as_raw_fd(), Mode::from_bits_truncate(PRIVATE_DIR))?;
        }
        Ok(Self(fd))
    }

    fn file(&self, name: impl AsRef<Path>, access: OFlag) -> io::Result<File> {
        let name = name.as_ref();
        let flags = access | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let mode = Mode::from_bits_truncate(PRIVATE_FILE);
        let file = File::from(open_at(Some(self.0.as_fd()), name, flags, mode)?);
        if !file.metadata()?.is_file() {
            return Err(refused(name, "is not a regular file"));
        }
        let status = OFlag::from_bits_truncate(fcntl(file.as_raw_fd(), FcntlArg::F_GETFL)?);
        fcntl(
            file.as_raw_fd(),
            FcntlArg::F_SETFL(status - OFlag::O_NONBLOCK),
        )?;
        Ok(file)
    }

    pub(crate) fn create_new(&self, name: impl AsRef<Path>) -> io::Result<File> {
        self.file(name, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)
    }

    pub(crate) fn create_private_file(&self, name: &str) -> io::Result<File> {
        match self.create_new(name) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                self.remove_file(name)?;
                self.create_new(name)
            }
            other => other,
        }
    }

    pub(crate) fn unnamed_file(&self) -> io::Result<File> {
        let flags = OFlag::O_TMPFILE | OFlag::O_EXCL | OFlag::O_RDWR | OFlag::O_CLOEXEC;
        let mode = Mode::from_bits_truncate(PRIVATE_FILE);
        let file = open_at(Some(self.0.as_fd()), Path::new("."), flags, mode)?;
        Ok(file.into())
    }

    fn link(&self, from: &str, to: &str) -> io::Result<()> {
        Ok(linkat(self.raw(), from, self.raw(), to, AtFlags::empty())?)
    }

    pub(crate) fn remove_file(&self, name: &str) -> io::Result<()> {
        Ok(unlinkat(self.raw(), name, UnlinkatFlags::NoRemoveDir)?)
    }

    pub(crate) fn remove_dir(&self, name: &str) -> io::Result<()> {
        Ok(unlinkat(self.raw(), name, UnlinkatFlags::RemoveDir)?)
    }

    fn names(&self) -> Vec<String> {
        let Ok(mut dir) = Dir::openat(self.raw(), ".", directory_flags(), Mode::empty()) else {
            return Vec::new();
        };
        dir.iter()
            .map_while(Result::ok)
            .filter_map(|entry| entry.file_name().to_str().ok().map(str::to_string))
            .filter(|name| name != "." && name != "..")
            .collect()
    }

    pub(crate) fn clear(&self) {
        for name in self.names() {
            let _ = self.remove_file(&name);
        }
    }

    pub(crate) fn remove_stale_files(&self, max_age: Duration) -> usize {
        let now = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map_or(0, |since| since.as_secs());
        let stale = |name: &String| {
            fstatat(self.raw(), name.as_str(), AtFlags::AT_SYMLINK_NOFOLLOW).is_ok_and(|stat| {
                stat.st_mode & SFlag::S_IFMT.bits() == SFlag::S_IFREG.bits()
                    && now.saturating_sub(stat.st_mtime.max(0) as u64) > max_age.as_secs()
            })
        };
        self.names()
            .iter()
            .filter(|name| stale(name))
            .filter(|name| self.remove_file(name).is_ok())
            .count()
    }

    fn untouched_for(&self) -> Option<Duration> {
        let file = File::from(self.0.try_clone().ok()?);
        file.metadata().ok()?.modified().ok()?.elapsed().ok()
    }

    pub(crate) fn sweep_unleased_matching(&self, keep: impl Fn(&str) -> bool) -> usize {
        let reapable = |dir: &Self| match dir.file(LEASE_FILE, OFlag::O_RDWR) {
            Ok(lock) => try_lock_exclusive(&lock),
            Err(_) => dir.untouched_for().is_some_and(|age| age > LEASE_GRACE),
        };
        self.names()
            .into_iter()
            .filter(|name| keep(name))
            .filter(|name| {
                self.child(name, false).is_ok_and(|dir| {
                    let reap = reapable(&dir);
                    if reap {
                        dir.clear();
                    }
                    reap
                }) && self.remove_dir(name).is_ok()
            })
            .count()
    }
}

fn split(path: &Path) -> io::Result<(DirFd, &Path)> {
    let name = path
        .file_name()
        .ok_or_else(|| refused(path, "has no file name"))?;
    let parent = path.parent().unwrap_or(Path::new("."));
    Ok((DirFd::open(parent)?, Path::new(name)))
}

pub(crate) fn private_dir(path: &Path) -> io::Result<DirFd> {
    let (parent, name) = split(path)?;
    parent.child(name, true)
}

pub(crate) fn existing_private_dir(path: &Path) -> io::Result<DirFd> {
    let (parent, name) = split(path)?;
    parent.child(name, false)
}

fn vet_private_file(path: &Path, file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !owned_by_us(meta.uid()) {
        return Err(refused(path, "is owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(PRIVATE_FILE))?;
    }
    Ok(())
}

fn open_private(path: &Path, access: OFlag) -> io::Result<File> {
    let (dir, name) = split(path)?;
    let file = dir.file(name, access)?;
    vet_private_file(path, &file)?;
    Ok(file)
}

pub fn open_private_append(path: &Path) -> io::Result<File> {
    open_private(path, OFlag::O_WRONLY | OFlag::O_APPEND | OFlag::O_CREAT)
}

pub fn open_private_read(path: &Path) -> io::Result<File> {
    open_private(path, OFlag::O_RDONLY)
}

pub(crate) fn open_unfollowed(path: &Path) -> io::Result<File> {
    let (dir, name) = split(path)?;
    dir.file(name, OFlag::O_RDONLY)
}

pub(crate) fn unnamed_beside(path: &Path) -> io::Result<File> {
    let (dir, _) = split(path)?;
    dir.unnamed_file()
}

/// One call that fills a buffer and, given none, says how large it has to be.
fn sized(call: impl Fn(*mut u8, usize) -> isize) -> io::Result<Vec<u8>> {
    let len = Errno::result(call(std::ptr::null_mut(), 0))?;
    let mut buf = vec![0; len.unsigned_abs()];
    let len = Errno::result(call(buf.as_mut_ptr(), buf.len()))?;
    buf.truncate(len.unsigned_abs());
    Ok(buf)
}

/// Gives `to` the extended attributes of `from`, its access control list among them.
pub(crate) fn copy_xattrs(from: &File, to: &File) -> io::Result<()> {
    let (from, to) = (from.as_raw_fd(), to.as_raw_fd());
    // SAFETY: `flistxattr` writes at most `len` bytes to `buf`, or none when `len` is 0.
    let names = sized(|buf, len| unsafe { nix::libc::flistxattr(from, buf.cast(), len) });
    let names = match names {
        Err(e) if e.raw_os_error() == Some(nix::libc::ENOTSUP) => return Ok(()),
        other => other?,
    };
    for name in names.split_inclusive(|&b| b == 0) {
        let name = CStr::from_bytes_with_nul(name).map_err(io::Error::other)?;
        // SAFETY: `name` ends in NUL; `fgetxattr` writes at most `len` bytes to `buf`.
        let value = sized(|buf, len| unsafe {
            nix::libc::fgetxattr(from, name.as_ptr(), buf.cast(), len)
        })?;
        // SAFETY: `name` ends in NUL and `value` is readable for its length.
        let set = unsafe {
            nix::libc::fsetxattr(to, name.as_ptr(), value.as_ptr().cast(), value.len(), 0)
        };
        Errno::result(set)?;
    }
    Ok(())
}

#[repr(C)]
struct CloneRange {
    src_fd: i64,
    src_offset: u64,
    src_length: u64,
    dest_offset: u64,
}

pub(crate) fn reflink_range(
    src: &File,
    src_offset: u64,
    src_length: u64,
    dst: &File,
    dest_offset: u64,
) -> io::Result<()> {
    let range = CloneRange {
        src_fd: src.as_raw_fd().into(),
        src_offset,
        src_length,
        dest_offset,
    };
    // SAFETY: FICLONERANGE reads one `file_clone_range`, whose layout the `repr(C)` `CloneRange`
    // matches; `range` is live, and the `&File` borrows keep both descriptors open.
    let rc = unsafe { nix::libc::ioctl(dst.as_raw_fd(), FICLONERANGE, &raw const range) };
    Ok(Errno::result(rc).map(drop)?)
}

/// The lock dies with its owner and is taken before the file gets its name, so a sweep never finds a live lease unlocked.
pub(crate) struct Lease {
    _file: File,
}

impl Lease {
    pub(crate) fn acquire(dir: &DirFd) -> io::Result<Self> {
        static SEQ: AtomicU64 = AtomicU64::new(0);
        let seq = SEQ.fetch_add(1, Ordering::Relaxed);
        let pending = format!("lease.{}-{seq}", std::process::id());
        let file = dir.file(&pending, OFlag::O_RDWR | OFlag::O_CREAT | OFlag::O_EXCL)?;
        let locked = try_lock_exclusive(&file);
        let published = dir.link(&pending, LEASE_FILE);
        dir.remove_file(&pending)?;
        match published {
            Ok(()) if locked => return Ok(Self { _file: file }),
            Err(e) if e.kind() != io::ErrorKind::AlreadyExists => return Err(e),
            _ => {}
        }
        let file = dir.file(LEASE_FILE, OFlag::O_RDWR)?;
        vet_private_file(Path::new(LEASE_FILE), &file)?;
        if try_lock_exclusive(&file) {
            Ok(Self { _file: file })
        } else {
            Err(io::Error::other("undo store is leased by another process"))
        }
    }
}

fn try_lock_exclusive(file: &File) -> bool {
    // SAFETY: flock takes only integers, and the `&File` borrow keeps the descriptor open.
    let rc = unsafe { nix::libc::flock(file.as_raw_fd(), nix::libc::LOCK_EX | nix::libc::LOCK_NB) };
    rc == 0
}

pub(crate) fn format_time(format: &str, epoch: i64) -> Vec<u8> {
    let Ok(format) = std::ffi::CString::new(format) else {
        return Vec::new();
    };
    let broken_down = |at: nix::libc::time_t| {
        let mut tm = std::mem::MaybeUninit::<nix::libc::tm>::uninit();
        // SAFETY: `at` is a live `time_t` and `tm` is writable space for one `tm`.
        let done = unsafe { nix::libc::localtime_r(&at, tm.as_mut_ptr()) };
        // SAFETY: a non-null return means localtime_r filled `tm`.
        (!done.is_null()).then(|| unsafe { tm.assume_init() })
    };
    let mut buffer = [0u8; STRFTIME_BUFFER];
    let len = broken_down(epoch)
        .or_else(|| broken_down(0))
        // SAFETY: `buffer` is writable for the length passed, `format` is a NUL-terminated
        // `CString`, and `tm` was initialised by localtime_r.
        .map_or(0, |tm| unsafe {
            nix::libc::strftime(
                buffer.as_mut_ptr().cast(),
                buffer.len(),
                format.as_ptr(),
                &tm,
            )
        });
    buffer[..len].to_vec()
}

#[cfg(test)]
#[path = "../../tests/unit/sys/fs_util.rs"]
mod tests;
