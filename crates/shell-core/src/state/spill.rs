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

fn dir() -> io::Result<(PathBuf, DirFd)> {
    if let Some((path, _)) = PINNED.get() {
        return Ok((path.clone(), DirFd::open(path)?));
    }
    let dir = base_path();
    let handle = private_dir(&dir)?;
    Ok((dir, handle))
}

pub fn write(bytes: &[u8], ext: &str) -> io::Result<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let (dir, handle) = dir()?;
    let name = format!("spill-{}-{nanos}-{seq}.{ext}", std::process::id());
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
mod tests {
    #![expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
    )]
    use super::*;

    #[test]
    fn a_spill_past_the_cap_is_cut_and_ends_in_a_truncation_marker() {
        let path = write(&vec![b'a'; MAX_BYTES + 10], "log").unwrap();
        let spilled = std::fs::read(&path).unwrap();
        std::fs::remove_file(&path).unwrap();
        let tail = String::from_utf8_lossy(&spilled[spilled.len() - 80..]).into_owned();
        assert!(tail.contains("truncated"), "{tail:?}");
        assert!(spilled.len() < MAX_BYTES + 200);
    }
}
