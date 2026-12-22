use std::fs::File;
use std::io::{self, Read};
use std::path::{Component, Path, PathBuf};

use shell_core::{Endpoint, Session};

use super::common::resolve_path;
use super::fs_ops::describe;
use super::lookup;
use shell_core::exec::args::Args;

const CHUNK: usize = 64 * 1024;
const CAPTURE_CAP: usize = 16 * 1024 * 1024;

pub(crate) enum Operand {
    Plain,
    Null,
    Substitution(u32),
}

fn normalized(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::ParentDir => {
                out.pop();
            }
            Component::CurDir => {}
            other => out.push(other),
        }
    }
    out
}

fn is_process(who: &str) -> bool {
    who.bytes().all(|b| b.is_ascii_digit()) || ["self", "thread-self"].contains(&who)
}

fn descriptor_number(path: &Path) -> Option<u32> {
    let path = normalized(path);
    let text = path.to_str()?.strip_prefix('/')?;
    let parts: Vec<&str> = text.split('/').collect();
    let number = |n: &str| n.parse().ok();
    match parts.as_slice() {
        ["dev", "stdin"] => Some(0),
        ["dev", "stdout"] => Some(1),
        ["dev", "stderr"] => Some(2),
        ["dev", "fd", n] => number(n),
        ["proc", who, "fd", n] | ["proc", who, "task", _, "fd", n] if is_process(who) => number(n),
        _ => None,
    }
}

pub(crate) fn classify(session: &Session, path: &Path) -> io::Result<Operand> {
    if normalized(path) == Path::new("/dev/null") {
        return Ok(Operand::Null);
    }
    if let Some(n) = descriptor_number(path) {
        return if session.is_procsubst_fd(n) {
            Ok(Operand::Substitution(n))
        } else {
            Err(refused())
        };
    }
    match std::fs::metadata(path) {
        Ok(meta) if !meta.is_file() && !meta.is_dir() => Err(refused()),
        _ => Ok(Operand::Plain),
    }
}

fn refused() -> io::Error {
    io::Error::new(
        io::ErrorKind::PermissionDenied,
        "dry_run reads only regular files, /dev/null and process substitutions",
    )
}

pub(crate) fn read_guarded(session: &Session, path: &Path) -> io::Result<Option<Vec<u8>>> {
    if !session.sandbox().dry_run {
        return Ok(None);
    }
    match classify(session, path)? {
        Operand::Plain => Ok(None),
        Operand::Null => Ok(Some(Vec::new())),
        Operand::Substitution(n) => match session.fds.get(n) {
            Some(Endpoint::File(fd)) => drain(session, File::from(fd.try_clone()?)).map(Some),
            _ => Err(refused()),
        },
    }
}

fn drain(session: &Session, mut source: File) -> io::Result<Vec<u8>> {
    let mut bytes = Vec::new();
    let mut chunk = vec![0u8; CHUNK];
    loop {
        if session.kill.is_killed() {
            return Err(io::Error::new(io::ErrorKind::Interrupted, "command killed"));
        }
        let n = match source.read(&mut chunk) {
            Ok(0) => return Ok(bytes),
            Ok(n) => n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        };
        if bytes.len() + n > CAPTURE_CAP {
            return Err(io::Error::other(format!(
                "output exceeds the {} MiB capture limit",
                CAPTURE_CAP >> 20
            )));
        }
        bytes.extend_from_slice(&chunk[..n]);
    }
}

pub fn dry_run_read_refusal(session: &Session, name: &str, args: &[String]) -> Option<String> {
    let sig = lookup(name)?.signature();
    if sig.name != "cat" {
        return None;
    }
    let parsed = Args::parse(sig, args).ok()?;
    parsed
        .operands
        .iter()
        .filter(|operand| **operand != "-")
        .find_map(|operand| {
            classify(session, &resolve_path(session, operand))
                .err()
                .map(|e| format!("cat: {operand}: {}", describe(&e)))
        })
}
