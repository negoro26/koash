use std::fmt;

pub const MAX_WORDS: usize = 4_194_304;
pub const MAX_ITEMS: usize = 1 << 26;
pub const MAX_SCAN: usize = 1 << 26;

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

#[derive(Default)]
pub struct Meter {
    items: usize,
    scanned: usize,
}

impl Meter {
    pub fn list(&self, len: usize) -> Result<(), Overrun> {
        if len > MAX_WORDS { Err(WORDS) } else { Ok(()) }
    }

    pub fn product(&self, a: usize, b: usize) -> Result<usize, Overrun> {
        let len = a.checked_mul(b).ok_or(WORDS)?;
        self.list(len)?;
        Ok(len)
    }

    pub fn scan(&mut self, len: usize) -> Result<(), Overrun> {
        self.scanned = self.scanned.saturating_add(len);
        if self.scanned > MAX_SCAN {
            return Err(Overrun {
                limit: MAX_SCAN,
                unit: "scan steps",
            });
        }
        Ok(())
    }

    pub fn word(&mut self, len: usize) -> Result<(), Overrun> {
        self.items = self.items.saturating_add(len + 1);
        if self.items > MAX_ITEMS {
            return Err(Overrun {
                limit: MAX_ITEMS,
                unit: "characters",
            });
        }
        Ok(())
    }
}

pub struct Matches {
    seen: usize,
    limit: usize,
}

impl Default for Matches {
    fn default() -> Self {
        Self::within(MAX_WORDS)
    }
}

impl Matches {
    pub fn within(limit: usize) -> Self {
        Self { seen: 0, limit }
    }

    pub fn add(&mut self, n: usize) -> Result<(), Overrun> {
        self.seen = self.seen.saturating_add(n);
        if self.seen > self.limit {
            Err(Overrun {
                limit: self.limit,
                unit: "paths",
            })
        } else {
            Ok(())
        }
    }
}
