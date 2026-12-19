use std::ffi::OsStr;
use std::fs::{self, File, OpenOptions};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::os::unix::fs::{FileTypeExt, MetadataExt, OpenOptionsExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::{Path, PathBuf};

use nix::errno::Errno;
use nix::fcntl::{Flock, FlockArg, OFlag};
use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::unistd::geteuid;
use shell_core::value::{Code, StructuredDiagnostic};

fn refuse(message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::SocketBind, message, None, None)
}

fn io(error: &std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::SocketBind, error, None)
}

fn require_private_dir(dir: &Path, meta: &fs::Metadata) -> Result<(), StructuredDiagnostic> {
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(refuse(format!(
            "socket directory `{}` must be a directory you own with mode 0700",
            dir.display()
        )));
    }
    Ok(())
}

#[expect(
    clippy::disallowed_methods,
    reason = "the socket directory is server-owned and reached through a held directory fd"
)]
fn reclaim(at: &Path, shown: &Path) -> Result<(), StructuredDiagnostic> {
    let meta = match fs::symlink_metadata(at) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io(&e)),
    };
    if !meta.file_type().is_socket() {
        return Err(refuse(format!(
            "`{}` exists and is not a socket; refusing to replace it",
            shown.display()
        )));
    }
    match UnixStream::connect(at) {
        Ok(_) => Err(refuse(format!(
            "a server is already listening on `{}`",
            shown.display()
        ))),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            fs::remove_file(at).map_err(|e| io(&e))
        }
        Err(e) => Err(io(&e)),
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the socket directory is server-owned and reached through a held directory fd"
)]
fn claim(anchor: &Path, name: &OsStr, shown: &Path) -> Result<Flock<File>, StructuredDiagnostic> {
    let mut lock_name = name.to_os_string();
    lock_name.push(".lock");
    let file = OpenOptions::new()
        .create(true)
        .append(true)
        .mode(0o600)
        .custom_flags(OFlag::O_NOFOLLOW.bits())
        .open(anchor.join(lock_name))
        .map_err(|e| io(&e))?;
    Flock::lock(file, FlockArg::LockExclusiveNonblock).map_err(|(_, errno)| {
        if errno == Errno::EWOULDBLOCK {
            refuse(format!(
                "another server already claims `{}`",
                shown.display()
            ))
        } else {
            io(&std::io::Error::from(errno))
        }
    })
}

pub(crate) struct Bound {
    pub(crate) listener: UnixListener,
    _claim: Flock<File>,
}

#[expect(
    clippy::disallowed_methods,
    reason = "the socket directory is server-owned and reached through a held directory fd"
)]
pub(crate) fn bind_private(path: &Path) -> Result<Bound, StructuredDiagnostic> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    let name = path
        .file_name()
        .ok_or_else(|| refuse(format!("`{}` does not name a socket file", path.display())))?;
    let held = File::open(dir).map_err(|e| io(&e))?;
    require_private_dir(dir, &held.metadata().map_err(|e| io(&e))?)?;
    let anchor = PathBuf::from(format!("/proc/self/fd/{}", held.as_raw_fd()));
    let claim = claim(&anchor, name, path)?;
    let at = anchor.join(name);
    reclaim(&at, path)?;
    let listener = UnixListener::bind(&at).map_err(|e| io(&e))?;
    fs::set_permissions(&at, fs::Permissions::from_mode(0o600)).map_err(|e| io(&e))?;
    Ok(Bound {
        listener,
        _claim: claim,
    })
}

fn peer_uid(stream: &UnixStream) -> Option<u32> {
    getsockopt(stream, PeerCredentials)
        .ok()
        .map(|peer| peer.uid())
}

pub(crate) fn same_user(stream: &UnixStream) -> bool {
    peer_uid(stream) == Some(geteuid().as_raw())
}

pub fn check_server(stream: &UnixStream) -> Result<(), String> {
    match peer_uid(stream) {
        Some(uid) if uid == geteuid().as_raw() => Ok(()),
        Some(uid) => Err(format!("is served by uid {uid}, not by you")),
        None => Err("has a server whose credentials cannot be read".to_string()),
    }
}
