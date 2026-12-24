use std::fs::File;
use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::sys::fs_util::{DirFd, Lease, existing_private_dir, private_dir};

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const TRUNCATED: &str = "\n[koa: output truncated]\n";

static PINNED: OnceLock<(PathBuf, Lease)> = OnceLock::new();

fn base_path() -> PathBuf {
    match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(runtime) => PathBuf::from(runtime).join("koa"),
        None => std::env::temp_dir().join(format!("koa-{}", nix::unistd::geteuid())),
    }
}

pub fn pin_worker_dir() -> io::Result<PathBuf> {
    if let Some((path, _)) = PINNED.get() {
        return Ok(path.clone());
    }
    let base = base_path();
    let base_handle = private_dir(&base)?;
    static NONCE: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = NONCE.fetch_add(1, Ordering::Relaxed);
    let name = format!("w{}-{nanos}-{seq}", std::process::id());
    let handle = base_handle.child(&name, true)?;
    let lease = Lease::acquire(&handle)?;
    let path = base.join(name);
    let (stored, _) = PINNED.get_or_init(|| (path, lease));
    Ok(stored.clone())
}

pub(crate) fn unnamed_file() -> io::Result<File> {
    let (_, handle) = dir()?;
    handle.unnamed_file().or_else(|_| {
        let name = unique_name("undo");
        let file = handle.create_private_file(&name)?;
        handle.remove_file(&name)?;
        Ok(file)
    })
}

fn unique_name(kind: &str) -> String {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    format!("{kind}-{}-{nanos}-{seq}", std::process::id())
}

fn dir() -> io::Result<(PathBuf, DirFd)> {
    if let Some((path, _)) = PINNED.get() {
        return Ok((path.clone(), DirFd::open(path)?));
    }
    let dir = base_path();
    let handle = private_dir(&dir)?;
    Ok((dir, handle))
}

pub fn write(bytes: &[u8], ext: &str) -> io::Result<PathBuf> {
    let (dir, handle) = dir()?;
    let name = format!("{}.{ext}", unique_name("spill"));
    let mut file = handle.create_private_file(&name)?;
    let head = &bytes[..bytes.len().min(MAX_BYTES)];
    file.write_all(head)?;
    if head.len() < bytes.len() {
        file.write_all(TRUNCATED.as_bytes())?;
    }
    Ok(dir.join(name))
}

pub fn sweep_stale(max_age: Duration) -> usize {
    let Ok(handle) = existing_private_dir(&base_path()) else {
        return 0;
    };
    let files = handle.remove_stale_files(max_age);
    let dirs = handle.sweep_unleased_matching(|name| name.starts_with('w'));
    files + dirs
}

#[cfg(test)]
#[path = "../../tests/unit/state/spill.rs"]
mod tests;
