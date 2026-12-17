use std::fmt;

pub const MAX_WORDS: usize = 1 << 20;
pub const MAX_ITEMS: usize = 1 << 24;
pub const MAX_SCAN: usize = 1 << 26;
pub const MAX_BYTES: usize = 1 << 27;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Overrun {
    pub limit: usize,
    pub unit: &'static str,
}

impl fmt::Display for Overrun {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "over the limit of {} {}", self.limit, self.unit)
    }
}

const WORDS: Overrun = Overrun {
    limit: MAX_WORDS,
    unit: "words",
};

fn charge(counter: &mut usize, n: usize, limit: usize, unit: &'static str) -> Result<(), Overrun> {
    *counter = counter.saturating_add(n);
    if *counter > limit {
        Err(Overrun { limit, unit })
    } else {
        Ok(())
    }
}

pub struct Budget {
    words: usize,
    items: usize,
    scanned: usize,
    paths: usize,
    bytes: usize,
    path_limit: usize,
}

impl Default for Budget {
    fn default() -> Self {
        Self::with_path_limit(MAX_WORDS)
    }
}

impl Budget {
    pub fn with_path_limit(path_limit: usize) -> Self {
        Self {
            words: 0,
            items: 0,
            scanned: 0,
            paths: 0,
            bytes: 0,
            path_limit,
        }
    }

    pub fn list(&self, len: usize) -> Result<(), Overrun> {
        if self.words.saturating_add(len) > MAX_WORDS {
            Err(WORDS)
        } else {
            Ok(())
        }
    }

    pub fn product(&self, a: usize, b: usize) -> Result<usize, Overrun> {
        let len = a.checked_mul(b).ok_or(WORDS)?;
        self.list(len)?;
        Ok(len)
    }

    pub fn words(&mut self, n: usize) -> Result<(), Overrun> {
        charge(&mut self.words, n, MAX_WORDS, "words")
    }

    pub fn scan(&mut self, n: usize) -> Result<(), Overrun> {
        charge(&mut self.scanned, n, MAX_SCAN, "scan steps")
    }

    pub fn chars(&mut self, n: usize) -> Result<(), Overrun> {
        charge(&mut self.items, n, MAX_ITEMS, "characters")
    }

    pub fn word(&mut self, len: usize) -> Result<(), Overrun> {
        self.chars(len.saturating_add(1))
    }

    pub fn scanned(&self) -> usize {
        self.scanned
    }

    pub fn path(&mut self, bytes: usize) -> Result<(), Overrun> {
        charge(&mut self.paths, 1, self.path_limit, "paths")?;
        charge(&mut self.bytes, bytes, MAX_BYTES, "path bytes")
    }
}
