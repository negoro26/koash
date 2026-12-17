use std::fs::{File, OpenOptions};
use std::io::{self, Write};
use std::os::fd::AsRawFd;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};
use std::time::Duration;

const FICLONE: nix::libc::c_ulong = 0x4004_9409;
const PRIVATE_DIR: u32 = 0o700;
const PRIVATE_FILE: u32 = 0o600;

/// A directory with no lease file this young may still be under construction by its owner.
const LEASE_GRACE: Duration = Duration::from_secs(60);

fn refused(path: &Path, why: &str) -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        format!("{} {why}", path.display()),
    )
}

fn ours(meta: &std::fs::Metadata) -> bool {
    meta.uid() == nix::unistd::geteuid().as_raw()
}

/// Creates the directory 0700, or adopts an existing one only if it is a real directory owned by this user, tightening its mode.
pub(crate) fn private_dir(path: &Path) -> io::Result<()> {
    match std::fs::DirBuilder::new().mode(PRIVATE_DIR).create(path) {
        Ok(()) => return Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    let meta = std::fs::symlink_metadata(path)?;
    if !meta.is_dir() {
        return Err(refused(path, "is not a real directory"));
    }
    if !ours(&meta) {
        return Err(refused(path, "is owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(PRIVATE_DIR))?;
    }
    Ok(())
}

fn exclusive_options() -> OpenOptions {
    let mut options = OpenOptions::new();
    options
        .write(true)
        .create_new(true)
        .mode(PRIVATE_FILE)
        .custom_flags(nix::libc::O_NOFOLLOW);
    options
}

/// Creates a new 0600 file that is never a link; a leftover entry of that name is unlinked first.
pub(crate) fn create_private_file(path: &Path) -> io::Result<File> {
    match exclusive_options().open(path) {
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            std::fs::remove_file(path)?;
            exclusive_options().open(path)
        }
        other => other,
    }
}

fn vet_private_file(path: &Path, file: &File) -> io::Result<()> {
    let meta = file.metadata()?;
    if !meta.is_file() {
        return Err(refused(path, "is not a regular file"));
    }
    if !ours(&meta) {
        return Err(refused(path, "is owned by another user"));
    }
    if meta.mode() & 0o077 != 0 {
        file.set_permissions(std::fs::Permissions::from_mode(PRIVATE_FILE))?;
    }
    Ok(())
}

pub fn open_private_append(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(PRIVATE_FILE)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)?;
    vet_private_file(path, &file)?;
    Ok(file)
}

pub fn open_private_read(path: &Path) -> io::Result<File> {
    let file = OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)?;
    vet_private_file(path, &file)?;
    Ok(file)
}

pub(crate) fn open_unfollowed(path: &Path) -> io::Result<File> {
    OpenOptions::new()
        .read(true)
        .custom_flags(nix::libc::O_NOFOLLOW)
        .open(path)
}

pub(crate) fn reflink(src: &File, dst: &File) -> io::Result<()> {
    let rc = unsafe { nix::libc::ioctl(dst.as_raw_fd(), FICLONE, src.as_raw_fd()) };
    if rc == 0 {
        Ok(())
    } else {
        Err(io::Error::last_os_error())
    }
}

/// Born with at most its final permission bits, so a private file is never readable between creation and chmod.
pub(crate) fn restore_file(src: &Path, dst: &Path, mode: u32) -> io::Result<()> {
    let mut from = File::open(src)?;
    let mut to = OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(mode & 0o777)
        .open(dst)?;
    reflink(&from, &to).or_else(|_| io::copy(&mut from, &mut to).map(drop))
}

/// The kernel drops the lock when the process dies, which is how the sweep tells a crashed owner from a live one.
pub(crate) struct Lease {
    _file: File,
}

impl Lease {
    pub(crate) fn acquire(dir: &Path) -> io::Result<Self> {
        let path = dir.join("lease.lock");
        let file = match exclusive_options().read(true).open(&path) {
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                let file = OpenOptions::new()
                    .read(true)
                    .write(true)
                    .custom_flags(nix::libc::O_NOFOLLOW)
                    .open(&path)?;
                vet_private_file(&path, &file)?;
                file
            }
            other => other?,
        };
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

/// Never follows symlinks: a checkout that ships `.koa/undo` as a link must not turn the sweep into a delete of its target.
pub(crate) fn sweep_unleased_dirs(parent: &Path) -> usize {
    let Ok(entries) = std::fs::read_dir(parent) else {
        return 0;
    };
    let reapable = |path: &PathBuf| {
        let lock = OpenOptions::new()
            .read(true)
            .write(true)
            .custom_flags(nix::libc::O_NOFOLLOW)
            .open(path.join("lease.lock"));
        match lock {
            Ok(file) => try_lock_exclusive(&file),
            Err(_) => std::fs::metadata(path)
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                .is_some_and(|age| age > LEASE_GRACE),
        }
    };
    entries
        .flatten()
        .filter(|entry| entry.file_type().is_ok_and(|t| t.is_dir()))
        .map(|entry| entry.path())
        .filter(reapable)
        .filter(|path| std::fs::remove_dir_all(path).is_ok())
        .count()
}

fn is_real_dir(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok_and(|m| m.file_type().is_dir())
}

pub fn sweep_orphans(root: &Path) -> usize {
    let state = root.join(".koa");
    let undo = state.join("undo");
    if is_real_dir(&state) && is_real_dir(&undo) {
        sweep_unleased_dirs(&undo)
    } else {
        0
    }
}

pub(crate) fn state_dir(root: &Path) -> io::Result<PathBuf> {
    let dir = root.join(".koa");
    private_dir(&dir)?;
    match exclusive_options().open(dir.join(".gitignore")) {
        Ok(mut ignore) => ignore.write_all(b"*\n")?,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(e),
    }
    Ok(dir)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::os::unix::fs::symlink;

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
        create_private_file(&path).unwrap().write_all(b"x").unwrap();
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
        assert_eq!(mode(&path), 0o600);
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
        restore_file(&src, &dst, 0o600).unwrap();
        assert_eq!(std::fs::read_to_string(&dst).unwrap(), "data");
        assert_eq!(mode(&dst), 0o600);
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
