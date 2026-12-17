use std::time::{SystemTime, UNIX_EPOCH};
use std::{fmt, io};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UnixTime(pub u64);

impl UnixTime {
    pub fn from_system(time: io::Result<SystemTime>) -> Option<Self> {
        let since = time.ok()?.duration_since(UNIX_EPOCH).ok()?;
        Some(UnixTime(since.as_secs()))
    }

    pub(crate) fn human_datetime(self) -> String {
        let (days, rem) = (self.0 / 86_400, self.0 % 86_400);
        let (year, month, day) = civil_from_days(days as i64);
        format!(
            "{year:04}-{month:02}-{day:02} {:02}:{:02}",
            rem / 3600,
            rem % 3600 / 60
        )
    }
}

impl fmt::Display for UnixTime {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let (days, rem) = (self.0 / 86_400, self.0 % 86_400);
        let (year, month, day) = civil_from_days(days as i64);
        write!(
            f,
            "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}Z",
            rem / 3600,
            rem % 3600 / 60,
            rem % 60
        )
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FileMode(pub u32);

impl FileMode {
    pub(crate) fn unix_mode(self, kind: &str) -> String {
        let bits = self.0;
        let triplet = |shift: u32, special: u32, set: char| {
            let has = |bit: u32| bits & (bit << shift) != 0;
            [
                if has(0o4) { 'r' } else { '-' },
                if has(0o2) { 'w' } else { '-' },
                match (has(0o1), bits & special != 0) {
                    (true, true) => set,
                    (false, true) => set.to_ascii_uppercase(),
                    (true, false) => 'x',
                    (false, false) => '-',
                },
            ]
        };
        let mut text = String::with_capacity(10);
        text.push(match kind {
            "dir" => 'd',
            "symlink" => 'l',
            _ => '-',
        });
        text.extend(triplet(6, 0o4000, 's'));
        text.extend(triplet(3, 0o2000, 's'));
        text.extend(triplet(0, 0o1000, 't'));
        text
    }
}

impl fmt::Display for FileMode {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{:o}", self.0)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct OrBlank<T>(pub Option<T>);

// Howard Hinnant's civil_from_days: https://howardhinnant.github.io/date_algorithms.html#civil_from_days
fn civil_from_days(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = if z >= 0 { z } else { z - 146_096 } / 146_097;
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = mp + if mp < 10 { 3 } else { -9 };
    let year = y + if m <= 2 { 1 } else { 0 };
    (year, m, d)
}
