use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs_util::{create_private_file, private_dir};

pub const MAX_BYTES: usize = 64 * 1024 * 1024;

fn dir() -> io::Result<PathBuf> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(runtime) => PathBuf::from(runtime).join("koa"),
        None => std::env::temp_dir().join(format!("koa-{}", nix::unistd::geteuid())),
    };
    private_dir(&dir)?;
    Ok(dir)
}

/// Writes at most `MAX_BYTES` to a fresh 0600 file in a 0700 directory owned by this user.
pub fn write(bytes: &[u8], ext: &str) -> io::Result<PathBuf> {
    static SEQ: AtomicU64 = AtomicU64::new(0);
    let nanos = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let seq = SEQ.fetch_add(1, Ordering::Relaxed);
    let path = dir()?.join(format!("spill-{}-{nanos}-{seq}.{ext}", std::process::id()));
    create_private_file(&path)?.write_all(&bytes[..bytes.len().min(MAX_BYTES)])?;
    Ok(path)
}

pub fn sweep_stale(max_age: Duration) -> usize {
    let Ok(entries) = dir().and_then(std::fs::read_dir) else {
        return 0;
    };
    let stale = |entry: &std::fs::DirEntry| {
        entry.file_type().is_ok_and(|t| t.is_file())
            && entry
                .metadata()
                .and_then(|m| m.modified())
                .ok()
                .and_then(|modified| modified.elapsed().ok())
                > Some(max_age)
    };
    entries
        .flatten()
        .filter(stale)
        .filter(|entry| std::fs::remove_file(entry.path()).is_ok())
        .count()
}
