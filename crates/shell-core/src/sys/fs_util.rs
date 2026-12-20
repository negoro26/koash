use std::fs::File;
use std::io::IoSliceMut;
use std::io::{self, Write};
use std::os::fd::{AsRawFd, FromRawFd, OwnedFd, RawFd};
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use nix::dir::Dir;
use nix::errno::Errno;
use nix::fcntl::{AtFlags, FcntlArg, OFlag, fcntl, openat};
use nix::sys::socket::{ControlMessageOwned, MsgFlags, recvmsg};
use nix::sys::stat::{Mode, SFlag, fchmod, fstat, fstatat, mkdirat};
use nix::unistd::{UnlinkatFlags, unlinkat};

const STRFTIME_BUFFER: usize = 128;
const FICLONE: nix::libc::c_ulong = 0x4004_9409;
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

fn opened(fd: nix::Result<RawFd>) -> io::Result<OwnedFd> {
    Ok(unsafe { OwnedFd::from_raw_fd(fd?) })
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
        opened(openat(None, path, directory_flags(), Mode::empty())).map(Self)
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
        let fd = opened(openat(self.raw(), name, flags, Mode::empty())).map_err(|e| {
            match e.raw_os_error().map(Errno::from_raw) {
                Some(Errno::ELOOP | Errno::ENOTDIR) => refused(name, "is not a real directory"),
                _ => e,
            }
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

    pub(crate) fn identity(&self) -> io::Result<(u64, u64)> {
        let stat = fstat(self.0.as_raw_fd())?;
        Ok((stat.st_dev, stat.st_ino))
    }

    fn file(&self, name: impl AsRef<Path>, access: OFlag) -> io::Result<File> {
        let name = name.as_ref();
        let flags = access | OFlag::O_NOFOLLOW | OFlag::O_NONBLOCK | OFlag::O_CLOEXEC;
        let mode = Mode::from_bits_truncate(PRIVATE_FILE);
        let file = File::from(opened(openat(self.raw(), name, flags, mode))?);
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
        self.file(name, OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_EXCL)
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

    pub(crate) fn open_file(&self, name: &str) -> io::Result<File> {
        self.file(name, OFlag::O_RDONLY)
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

    fn sweep_unleased(&self) -> usize {
        self.sweep_unleased_matching(|_| true)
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

pub(crate) fn reflink(src: &File, dst: &File) -> io::Result<()> {
    let rc = unsafe { nix::libc::ioctl(dst.as_raw_fd(), FICLONE, src.as_raw_fd()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

pub(crate) fn restore_file(mut from: File, to: &mut File) -> io::Result<()> {
    reflink(&from, to).or_else(|_| io::copy(&mut from, to).map(drop))
}

/// The kernel drops the lock when the process dies, which is how the sweep tells a crashed owner from a live one.
pub(crate) struct Lease {
    _file: File,
}

impl Lease {
    pub(crate) fn acquire(dir: &DirFd) -> io::Result<Self> {
        let file = dir.file(LEASE_FILE, OFlag::O_RDWR | OFlag::O_CREAT)?;
        vet_private_file(Path::new(LEASE_FILE), &file)?;
        if try_lock_exclusive(&file) {
            Ok(Self { _file: file })
        } else {
            Err(io::Error::other("undo store is leased by another process"))
        }
    }
}

fn try_lock_exclusive(file: &File) -> bool {
    let rc = unsafe { nix::libc::flock(file.as_raw_fd(), nix::libc::LOCK_EX | nix::libc::LOCK_NB) };
    rc == 0
}

pub fn sweep_orphans(root: &Path) -> usize {
    DirFd::open(root)
        .and_then(|root| root.child(".koa", false))
        .and_then(|state| state.child("undo", false))
        .map_or(0, |undo| undo.sweep_unleased())
}

pub(crate) fn state_dir(root: &Path, create: bool) -> io::Result<DirFd> {
    let state = DirFd::open(root)?.child(".koa", create)?;
    if create {
        match state.create_new(".gitignore") {
            Ok(mut ignore) => ignore.write_all(b"*\n")?,
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(e),
        }
    }
    Ok(state)
}

pub(crate) fn format_time(format: &str, epoch: i64) -> Vec<u8> {
    let Ok(format) = std::ffi::CString::new(format) else {
        return Vec::new();
    };
    let broken_down = |at: nix::libc::time_t| {
        let mut tm = std::mem::MaybeUninit::<nix::libc::tm>::uninit();
        let done = unsafe { nix::libc::localtime_r(&at, tm.as_mut_ptr()) };
        (!done.is_null()).then(|| unsafe { tm.assume_init() })
    };
    let mut buffer = [0u8; STRFTIME_BUFFER];
    let len = broken_down(epoch)
        .or_else(|| broken_down(0))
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
mod tests {
    #![expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
    )]
    use super::*;
    use std::os::unix::fs::symlink;
    use std::path::PathBuf;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("koa-fsutil-{tag}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn mode(path: &Path) -> u32 {
        std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
    }

    #[test]
    fn a_private_file_replaces_a_planted_link_instead_of_writing_through_it() {
        let dir = scratch("link");
        let victim = dir.join("victim");
        std::fs::write(&victim, "precious").unwrap();
        let path = dir.join("snap");
        symlink(&victim, &path).unwrap();
        let parent = DirFd::open(&dir).unwrap();
        parent
            .create_private_file("snap")
            .unwrap()
            .write_all(b"x")
            .unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
        assert_eq!(mode(&path), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sweep_unlinks_through_the_held_directory_even_after_its_path_is_swapped() {
        let dir = scratch("sweep");
        let held = dir.join("spills");
        let elsewhere = dir.join("elsewhere");
        for d in [&held, &elsewhere] {
            std::fs::create_dir(d).unwrap();
            std::fs::write(d.join("stale"), "x").unwrap();
            std::fs::write(d.join("fresh"), "x").unwrap();
            let stale = File::options().write(true).open(d.join("stale")).unwrap();
            stale
                .set_modified(SystemTime::now() - Duration::from_secs(7200))
                .unwrap();
        }
        symlink(elsewhere.join("stale"), held.join("link")).unwrap();
        std::fs::create_dir(held.join("sub")).unwrap();
        let handle = DirFd::open(&held).unwrap();
        std::fs::rename(&held, dir.join("moved")).unwrap();
        symlink(&elsewhere, &held).unwrap();

        let removed = handle.remove_stale_files(Duration::from_secs(3600));

        assert_eq!(removed, 1);
        assert!(
            elsewhere.join("stale").exists(),
            "a file outside was unlinked"
        );
        assert!(!dir.join("moved/stale").exists());
        assert!(dir.join("moved/fresh").exists());
        assert!(dir.join("moved/sub").is_dir());
        assert!(std::fs::symlink_metadata(dir.join("moved/link")).is_ok());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_private_dir_is_created_0700_tightened_when_loose_and_refused_when_a_link() {
        let dir = scratch("dir");
        let made = dir.join("made");
        private_dir(&made).unwrap();
        assert_eq!(mode(&made), 0o700);

        let loose = dir.join("loose");
        std::fs::create_dir(&loose).unwrap();
        std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
        private_dir(&loose).unwrap();
        assert_eq!(mode(&loose), 0o700);

        let link = dir.join("link");
        symlink(&made, &link).unwrap();
        assert!(private_dir(&link).is_err());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_private_append_never_follows_a_link_and_tightens_an_old_file() {
        let dir = scratch("append");
        let victim = dir.join("victim");
        std::fs::write(&victim, "precious").unwrap();
        let link = dir.join("history");
        symlink(&victim, &link).unwrap();
        assert!(open_private_append(&link).is_err());
        assert!(open_private_read(&link).is_err());
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");

        let old = dir.join("old");
        std::fs::write(&old, "").unwrap();
        std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
        open_private_append(&old).unwrap().write_all(b"x").unwrap();
        assert_eq!(mode(&old), 0o600);
        let fresh = dir.join("fresh");
        open_private_append(&fresh).unwrap();
        assert_eq!(mode(&fresh), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_restored_file_ends_with_exactly_its_original_bits_and_never_a_wider_umask_default() {
        let dir = scratch("restore");
        let src = dir.join("src");
        std::fs::write(&src, "data").unwrap();
        let dst = dir.join("dst");
        let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC;
        let mut to = crate::policy::confine::Gate::Open
            .at(&dst)
            .unwrap()
            .open(flags, 0o600)
            .unwrap();
        restore_file(File::open(&src).unwrap(), &mut to).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "data");
        assert_eq!(mode(&dst), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_planted_fifo_is_refused_instead_of_hanging_the_open() {
        let dir = scratch("fifo");
        let fifo = dir.join("history");
        nix::unistd::mkfifo(&fifo, Mode::from_bits_truncate(0o600)).unwrap();
        let opens: [fn(&Path) -> io::Result<File>; 3] =
            [open_private_read, open_private_append, open_unfollowed];
        for open in opens {
            let (done, result) = std::sync::mpsc::channel();
            let path = fifo.clone();
            std::thread::spawn(move || done.send(open(&path).is_err()).unwrap_or(()));
            assert_eq!(result.recv_timeout(Duration::from_secs(5)), Ok(true));
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
