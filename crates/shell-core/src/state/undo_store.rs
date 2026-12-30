use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom};
use std::os::unix::fs::{FileExt, MetadataExt};
use std::path::Path;
use std::sync::{Arc, Weak};

use nix::sys::resource::{Resource, getrlimit};

use crate::state::spill;
use crate::sys::fs_util::{open_unfollowed, reflink_range, unnamed_beside};

const SHARED_ARENA_BYTES: u64 = 16 * 1024 * 1024;

#[derive(Debug, Clone)]
pub struct Snapshot {
    arena: Arc<File>,
    start: u64,
    len: u64,
    copied: u64,
    /// Device and inode of the file the bytes came from.
    pub(crate) inode: (u64, u64),
}

impl Snapshot {
    pub(crate) fn restore(&self, to: &mut File) -> io::Result<()> {
        if self.len == 0 {
            return Ok(());
        }
        let whole_blocks = self.len.next_multiple_of(self.arena.metadata()?.blksize());
        if reflink_range(&self.arena, self.start, whole_blocks, to, 0).is_ok() {
            return to.set_len(self.len);
        }
        let mut from = self.arena.as_ref();
        from.seek(SeekFrom::Start(self.start))?;
        io::copy(&mut from.take(self.len), to).map(drop)
    }

    /// Whether `file` holds exactly the saved bytes.
    pub(crate) fn same_as(&self, file: &File) -> bool {
        if !file.metadata().is_ok_and(|meta| meta.len() == self.len) {
            return false;
        }
        let (mut saved, mut present) = ([0u8; 16 * 1024], [0u8; 16 * 1024]);
        let mut at = 0;
        while at < self.len {
            let n = saved
                .len()
                .min(usize::try_from(self.len - at).unwrap_or(usize::MAX));
            if self
                .arena
                .read_exact_at(&mut saved[..n], self.start + at)
                .is_err()
                || file.read_exact_at(&mut present[..n], at).is_err()
                || saved[..n] != present[..n]
            {
                return false;
            }
            at += n as u64;
        }
        true
    }

    pub(crate) fn len(&self) -> u64 {
        self.len
    }

    pub(crate) fn copied_bytes(&self) -> u64 {
        self.copied
    }
}

pub(crate) enum SnapshotError {
    OverBudget,
    Io(io::Error),
}

impl From<io::Error> for SnapshotError {
    fn from(e: io::Error) -> Self {
        Self::Io(e)
    }
}

#[derive(Default)]
pub(crate) struct UndoStore {
    arenas: Vec<(u64, Weak<File>)>,
}

impl UndoStore {
    pub(crate) fn begin_entry(&mut self) {
        self.arenas.retain(|(_, arena)| {
            arena
                .upgrade()
                .and_then(|arena| arena.metadata().ok())
                .is_some_and(|meta| meta.len() < SHARED_ARENA_BYTES)
        });
    }

    pub(crate) fn snapshot(
        &mut self,
        src: &Path,
        copy_budget: u64,
    ) -> Result<Snapshot, SnapshotError> {
        let mut from = open_unfollowed(src)?;
        let source = from.metadata()?;
        let inode = (source.dev(), source.ino());
        let (limit, _) = getrlimit(Resource::RLIMIT_FSIZE).map_err(io::Error::from)?;
        let arena = self.arena(src, source.dev(), source.len(), limit)?;
        let meta = arena.metadata()?;
        let (end, block) = (meta.len(), meta.blksize());

        let start = end.next_multiple_of(block);
        if reflink_range(&from, 0, 0, &arena, start).is_ok() {
            let len = arena.metadata()?.len().saturating_sub(start);
            arena.set_len((start + len).next_multiple_of(block))?;
            return Ok(Snapshot {
                arena,
                start,
                len,
                copied: 0,
                inode,
            });
        }
        if source.len() > copy_budget.min(limit) {
            return Err(SnapshotError::OverBudget);
        }
        let mut to = arena.as_ref();
        to.seek(SeekFrom::Start(end))?;
        match io::copy(&mut from, &mut to) {
            Ok(len) => Ok(Snapshot {
                arena,
                start: end,
                len,
                copied: len,
                inode,
            }),
            Err(e) => {
                arena.set_len(end)?;
                Err(e.into())
            }
        }
    }

    fn arena(&mut self, src: &Path, dev: u64, len: u64, limit: u64) -> io::Result<Arc<File>> {
        let fits = |arena: &Arc<File>| {
            arena.metadata().is_ok_and(|meta| {
                let block = meta.blksize();
                let start = meta.len().next_multiple_of(block);
                start.saturating_add(len.next_multiple_of(block)) <= limit
            })
        };
        let shared = self
            .arenas
            .iter()
            .filter(|(of, _)| *of == dev)
            .find_map(|(_, arena)| arena.upgrade().filter(fits));
        if let Some(arena) = shared {
            return Ok(arena);
        }
        let arena = Arc::new(unnamed_beside(src).or_else(|_| spill::unnamed_file())?);
        self.arenas.push((dev, Arc::downgrade(&arena)));
        Ok(arena)
    }
}
