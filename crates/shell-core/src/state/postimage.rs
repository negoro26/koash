use std::collections::HashMap;
use std::ffi::OsString;
use std::fs::{self, File};
use std::hash::Hasher;
use std::io::{self, Read};
use std::os::unix::fs::MetadataExt;
use std::path::{Path, PathBuf};

use rustc_hash::FxHasher;

#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum Fingerprint {
    Absent,
    File { len: u64, mode: u32, hash: u64 },
    Dir { mode: u32, entries: Vec<OsString> },
    Link(PathBuf),
}

const HASH_CHUNK: usize = 16 * 1024;

pub(crate) fn hash_slices(slices: &[&[u8]]) -> u64 {
    let mut hasher = FxHasher::default();
    let mut buf = [0u8; HASH_CHUNK];
    let mut filled = 0;
    for mut bytes in slices.iter().copied() {
        while !bytes.is_empty() {
            if filled == 0 && bytes.len() >= HASH_CHUNK {
                let (chunk, rest) = bytes.split_at(HASH_CHUNK);
                hasher.write(chunk);
                bytes = rest;
            } else {
                let take = bytes.len().min(HASH_CHUNK - filled);
                buf[filled..filled + take].copy_from_slice(&bytes[..take]);
                filled += take;
                bytes = &bytes[take..];
                if filled == HASH_CHUNK {
                    hasher.write(&buf);
                    filled = 0;
                }
            }
        }
    }
    if filled > 0 {
        hasher.write(&buf[..filled]);
    }
    hasher.finish()
}

fn hash_contents(file: &mut File) -> io::Result<u64> {
    let mut hasher = FxHasher::default();
    let mut buf = [0u8; HASH_CHUNK];
    loop {
        let mut filled = 0;
        while filled < buf.len() {
            match file.read(&mut buf[filled..])? {
                0 => break,
                n => filled += n,
            }
        }
        if filled == 0 {
            return Ok(hasher.finish());
        }
        hasher.write(&buf[..filled]);
    }
}

fn fingerprint(path: &Path, bytes_left: &mut u64, max_entries: usize) -> Option<Fingerprint> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e)
            if matches!(
                e.kind(),
                io::ErrorKind::NotFound | io::ErrorKind::NotADirectory
            ) =>
        {
            return Some(Fingerprint::Absent);
        }
        Err(_) => return None,
    };
    if meta.is_symlink() {
        return fs::read_link(path).ok().map(Fingerprint::Link);
    }
    let mode = meta.mode() & 0o7777;
    if meta.is_dir() {
        let mut entries = fs::read_dir(path)
            .ok()?
            .map(|entry| entry.map(|e| e.file_name()))
            .take(max_entries + 1)
            .collect::<Result<Vec<_>, _>>()
            .ok()?;
        if entries.len() > max_entries {
            return None;
        }
        entries.sort();
        return Some(Fingerprint::Dir { mode, entries });
    }
    if !meta.is_file() || meta.len() > *bytes_left {
        return None;
    }
    *bytes_left -= meta.len();
    let hash = hash_contents(&mut File::open(path).ok()?).ok()?;
    Some(Fingerprint::File {
        len: meta.len(),
        mode,
        hash,
    })
}

#[derive(Debug, Default)]
pub(crate) enum Postimages {
    #[default]
    Pending,
    Unverifiable,
    Captured(Vec<(PathBuf, Fingerprint)>),
}

impl Postimages {
    pub(crate) fn capture<'a>(
        paths: impl Iterator<Item = &'a Path>,
        known: &HashMap<PathBuf, Fingerprint>,
        max_bytes: u64,
        max_entries: usize,
    ) -> Self {
        let mut bytes_left = max_bytes;
        paths
            .map(|path| {
                let fp = match known.get(path) {
                    Some(fp @ Fingerprint::File { len, .. }) if *len <= bytes_left => {
                        bytes_left -= *len;
                        fp.clone()
                    }
                    Some(Fingerprint::File { .. }) => return None,
                    _ => fingerprint(path, &mut bytes_left, max_entries)?,
                };
                Some((path.to_path_buf(), fp))
            })
            .collect::<Option<Vec<_>>>()
            .map_or(Self::Unverifiable, Self::Captured)
    }

    pub(crate) fn is_pending(&self) -> bool {
        matches!(self, Self::Pending)
    }

    pub(crate) fn is_unverifiable(&self) -> bool {
        matches!(self, Self::Unverifiable)
    }

    pub(crate) fn drifted(&self, max_bytes: u64, max_entries: usize) -> Option<Vec<&Path>> {
        let Self::Captured(expected) = self else {
            return None;
        };
        let mut bytes_left = max_bytes;
        Some(
            expected
                .iter()
                .filter(|(path, fp)| {
                    fingerprint(path, &mut bytes_left, max_entries).as_ref() != Some(fp)
                })
                .map(|(path, _)| path.as_path())
                .collect(),
        )
    }
}
