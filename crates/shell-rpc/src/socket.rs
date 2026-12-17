use std::fs;
use std::io::ErrorKind;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt};
use std::os::unix::net::{UnixListener, UnixStream};
use std::path::Path;

use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::unistd::geteuid;
use shell_value::{Code, StructuredDiagnostic};

fn refuse(message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::SocketBind, message, None, None)
}

fn io(error: &std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::SocketBind, error, None)
}

fn require_private_dir(dir: &Path) -> Result<(), StructuredDiagnostic> {
    let meta = fs::metadata(dir).map_err(|e| io(&e))?;
    if !meta.is_dir() || meta.uid() != geteuid().as_raw() || meta.mode() & 0o077 != 0 {
        return Err(refuse(format!(
            "socket directory `{}` must be a directory you own with mode 0700",
            dir.display()
        )));
    }
    Ok(())
}

fn reclaim(path: &Path) -> Result<(), StructuredDiagnostic> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(io(&e)),
    };
    if !meta.file_type().is_socket() {
        return Err(refuse(format!(
            "`{}` exists and is not a socket; refusing to replace it",
            path.display()
        )));
    }
    match UnixStream::connect(path) {
        Ok(_) => Err(refuse(format!(
            "a server is already listening on `{}`",
            path.display()
        ))),
        Err(e) if e.kind() == ErrorKind::ConnectionRefused => {
            fs::remove_file(path).map_err(|e| io(&e))
        }
        Err(e) => Err(io(&e)),
    }
}

pub(crate) fn bind_private(path: &Path) -> Result<UnixListener, StructuredDiagnostic> {
    let dir = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    require_private_dir(dir)?;
    reclaim(path)?;
    let listener = UnixListener::bind(path).map_err(|e| io(&e))?;
    fs::set_permissions(path, fs::Permissions::from_mode(0o600)).map_err(|e| io(&e))?;
    Ok(listener)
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
