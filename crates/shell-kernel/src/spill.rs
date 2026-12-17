use std::io::{self, Write};
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use crate::fs_util::{DirFd, private_dir};

pub const MAX_BYTES: usize = 64 * 1024 * 1024;
pub const TRUNCATED: &str = "\n[koa: output truncated]\n";

fn dir() -> io::Result<(PathBuf, DirFd)> {
    let dir = match std::env::var_os("XDG_RUNTIME_DIR").filter(|v| !v.is_empty()) {
        Some(runtime) => PathBuf::from(runtime).join("koa"),
        None => std::env::temp_dir().join(format!("koa-{}", nix::unistd::geteuid())),
    };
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
    let Ok(entries) = dir().and_then(|(path, _)| std::fs::read_dir(path)) else {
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

#[cfg(test)]
mod tests {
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
