use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::{self, Write};

use serde::{Deserialize, Serialize};

const SECRET_SUFFIXES: [&str; 4] = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];
const MIN_SECRET_LEN: usize = 8;
const MASK: &str = "[REDACTED]";
const MAX_LINE_NEEDLES: usize = 512;
const MAX_LINE_BYTES: usize = SeenSecrets::MAX_BYTES;

pub(crate) const PATTERN_SPECIAL: &str = "\\*?[]()|!@+";
pub(crate) const REGEX_SPECIAL: &str = "\\.+*?()|[]{}^$";

const FORMS: [fn(&str) -> String; 14] = [
    str::to_string,
    json_escaped,
    json_ascii,
    csv_quoted,
    markdown_escaped,
    tsv_escaped,
    compact_escaped,
    double_quoted,
    single_quoted,
    ansi_c_ascii,
    ansi_c_printf,
    printf_quoted,
    |secret| backslashed(secret, PATTERN_SPECIAL),
    |secret| backslashed(secret, REGEX_SPECIAL),
];

#[derive(Default, Clone)]
pub struct Redactor {
    needles: Vec<String>,
    raw: Vec<Box<[u8]>>,
    rows: Vec<Row>,
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("needles", &(self.needles.len() + self.raw.len()))
            .finish()
    }
}

#[derive(Debug, Default, Clone, Serialize, Deserialize)]
pub struct SeenSecrets {
    values: VecDeque<Box<[u8]>>,
}

fn json_escaped(secret: &str) -> String {
    let quoted = serde_json::Value::from(secret).to_string();
    quoted[1..quoted.len() - 1].to_string()
}

fn csv_quoted(secret: &str) -> String {
    secret.replace('"', "\"\"")
}

fn markdown_escaped(secret: &str) -> String {
    secret
        .replace('\\', "\\\\")
        .replace('|', "\\|")
        .replace('\n', " ")
        .replace('\r', "")
}

fn tsv_escaped(secret: &str) -> String {
    secret
        .replace('\\', "\\\\")
        .replace('\t', "\\t")
        .replace('\n', "\\n")
        .replace('\r', "\\r")
}

fn compact_escaped(secret: &str) -> String {
    secret.replace('\n', "\\n")
}

fn json_ascii(secret: &str) -> String {
    json_escaped(secret)
        .chars()
        .fold(String::new(), |mut out, ch| {
            if ch.is_ascii() {
                out.push(ch);
            } else {
                let mut units = [0; 2];
                for unit in ch.encode_utf16(&mut units) {
                    let _ = write!(out, "\\u{unit:04x}");
                }
            }
            out
        })
}

fn double_quoted(secret: &str) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        if matches!(ch, '\\' | '"' | '$' | '`') {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

fn backslashed(secret: &str, special: &str) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        if special.contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

fn single_quoted(secret: &str) -> String {
    secret.replace('\'', "'\\''")
}

fn ansi_c(secret: &str, escaped: fn(char) -> bool) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        match ch {
            '\x07' => out.push_str("\\a"),
            '\x08' => out.push_str("\\b"),
            '\t' => out.push_str("\\t"),
            '\n' => out.push_str("\\n"),
            '\x0b' => out.push_str("\\v"),
            '\x0c' => out.push_str("\\f"),
            '\r' => out.push_str("\\r"),
            '\x1b' => out.push_str("\\E"),
            '\\' => out.push_str("\\\\"),
            '\'' => out.push_str("\\'"),
            ch if escaped(ch) => {
                for byte in ch.to_string().bytes() {
                    let _ = write!(out, "\\{byte:03o}");
                }
            }
            ch => out.push(ch),
        }
        out
    })
}

fn ansi_c_ascii(secret: &str) -> String {
    ansi_c(secret, |ch| ch.is_ascii_control())
}

fn ansi_c_printf(secret: &str) -> String {
    ansi_c(secret, char::is_control)
}

fn printf_quoted(secret: &str) -> String {
    secret.chars().fold(String::new(), |mut out, ch| {
        if ch.is_ascii() && !ch.is_ascii_alphanumeric() && !"#%+-./:=@_~".contains(ch) {
            out.push('\\');
        }
        out.push(ch);
        out
    })
}

impl Redactor {
    pub fn is_secret(name: &[u8], value: &[u8]) -> bool {
        trim_row_ends(value).len() >= MIN_SECRET_LEN
            && SECRET_SUFFIXES.iter().any(|suffix| {
                name.len() >= suffix.len()
                    && name[name.len() - suffix.len()..].eq_ignore_ascii_case(suffix.as_bytes())
            })
    }

    pub fn secrets_in(env: &BTreeMap<String, String>) -> impl Iterator<Item = &[u8]> {
        env.iter()
            .filter(|(name, value)| Self::is_secret(name.as_bytes(), value.as_bytes()))
            .map(|(_, value)| value.as_bytes())
    }

    pub fn from_env(env: &BTreeMap<String, String>) -> Self {
        Self::from_values(Self::secrets_in(env))
    }

    pub fn from_values<'a>(values: impl IntoIterator<Item = &'a [u8]>) -> Self {
        Self::from_tiers(std::iter::empty(), values)
    }

    pub fn from_tiers<'a>(
        first: impl IntoIterator<Item = &'a [u8]>,
        rest: impl IntoIterator<Item = &'a [u8]>,
    ) -> Self {
        let mut distinct = HashSet::new();
        let mut needles = Vec::new();
        let mut raw = Vec::new();
        let mut cursors = Vec::new();
        let mut take = |value: &'a [u8], cursors: &mut Vec<LineCursor<'a>>| {
            let value = trim_row_ends(value);
            if value.len() < MIN_SECRET_LEN || !distinct.insert(value) {
                return;
            }
            let text = match std::str::from_utf8(value) {
                Ok(text) => Cow::Borrowed(text),
                Err(_) => {
                    raw.push(Box::from(value));
                    String::from_utf8_lossy(value)
                }
            };
            needles.extend(FORMS.iter().map(|form| form(&text)));
            cursors.push(LineCursor::new(value, text));
        };
        first
            .into_iter()
            .for_each(|value| take(value, &mut cursors));
        let split = cursors.len();
        rest.into_iter().for_each(|value| take(value, &mut cursors));
        let mut budget = LineBudget::reserved();
        for cursor in &mut cursors[..split] {
            while budget.room() && !cursor.done {
                cursor.step(&mut budget, &mut needles, &mut raw);
            }
        }
        budget.open();
        'rounds: loop {
            let mut active = false;
            for cursor in cursors[split..].iter_mut().filter(|cursor| !cursor.done) {
                if !budget.room() {
                    break 'rounds;
                }
                cursor.step(&mut budget, &mut needles, &mut raw);
                active |= !cursor.done;
            }
            if !active {
                break;
            }
        }
        let rows = cursors.iter().flat_map(LineCursor::rows).collect();
        needles.retain(|needle| needle.len() >= MIN_SECRET_LEN);
        Self { needles, raw, rows }.ordered()
    }

    fn ordered(mut self) -> Self {
        self.needles
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.needles.dedup();
        self.raw
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.rows.sort_by(|a, b| {
            (b.text.len(), &a.text, a.anchored).cmp(&(a.text.len(), &b.text, b.anchored))
        });
        self.rows.dedup();
        self
    }

    pub fn is_empty(&self) -> bool {
        self.needles.is_empty() && self.raw.is_empty()
    }

    pub fn overhang(&self) -> usize {
        let longest = self.needles.first().map(String::len);
        let longest_raw = self.raw.first().map(|raw| raw.len());
        longest.max(longest_raw).map_or(0, |longest| longest - 1)
    }

    pub fn masks(&self, text: &str) -> bool {
        self.needles
            .iter()
            .any(|needle| text.contains(needle.as_str()))
    }

    pub fn text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        let mut out = Cow::Borrowed(text);
        for needle in &self.needles {
            if out.contains(needle.as_str()) {
                out = Cow::Owned(out.replace(needle.as_str(), MASK));
            }
        }
        out
    }

    pub fn joined_rows(&self, text: String) -> String {
        let mut masked = None::<String>;
        for row in &self.rows {
            if let Some(next) = row.mask(masked.as_deref().unwrap_or(&text)) {
                masked = Some(next);
            }
        }
        masked.unwrap_or(text)
    }

    pub fn bytes(&self, bytes: Vec<u8>) -> Vec<u8> {
        let needles = self
            .raw
            .iter()
            .map(|raw| &**raw)
            .chain(self.needles.iter().map(String::as_bytes));
        needles.fold(bytes, |bytes, needle| {
            replace_bytes(&bytes, needle).unwrap_or(bytes)
        })
    }

    pub fn json(&self, value: &mut serde_json::Value) -> bool {
        use serde_json::Value;
        match value {
            Value::String(text) => match self.text(text) {
                Cow::Owned(clean) => {
                    *text = clean;
                    true
                }
                Cow::Borrowed(_) => false,
            },
            Value::Array(items) => items
                .iter_mut()
                .fold(false, |changed, item| self.json(item) | changed),
            Value::Object(map) => {
                let mut changed = false;
                for (key, mut item) in std::mem::take(map) {
                    changed |= self.json(&mut item);
                    let clean = self.text(&key);
                    changed |= matches!(clean, Cow::Owned(_));
                    map.insert(clean.into_owned(), item);
                }
                changed
            }
            Value::Number(number) => {
                let masked = self.masks(&number.to_string());
                if masked {
                    *value = Value::String(MASK.to_string());
                }
                masked
            }
            Value::Null | Value::Bool(_) => false,
        }
    }

    pub fn json_text<'a>(&self, text: &'a str) -> Cow<'a, str> {
        match serde_json::from_str::<serde_json::Value>(text) {
            Ok(mut value) => {
                if self.json(&mut value) || self.masks(text) {
                    Cow::Owned(value.to_string())
                } else {
                    Cow::Borrowed(text)
                }
            }
            Err(_) => self.text(text),
        }
    }
}

impl SeenSecrets {
    pub const MAX_VALUES: usize = 256;
    pub const MAX_BYTES: usize = 64 * 1024;

    pub fn remember<'a>(&mut self, values: impl IntoIterator<Item = &'a [u8]>) {
        let held: HashSet<&[u8]> = self.values.iter().map(|value| &**value).collect();
        let mut fresh = HashSet::new();
        let added: Vec<Box<[u8]>> = values
            .into_iter()
            .filter(|value| !held.contains(value) && fresh.insert(*value))
            .map(Box::from)
            .collect();
        self.values.extend(added);
        let mut bytes: usize = self.values.iter().map(|value| value.len()).sum();
        while self.values.len() > Self::MAX_VALUES || bytes > Self::MAX_BYTES {
            let Some(oldest) = self.values.pop_front() else {
                break;
            };
            bytes -= oldest.len();
        }
    }

    pub fn iter(&self) -> impl DoubleEndedIterator<Item = &[u8]> {
        self.values.iter().map(|value| &**value)
    }
}

#[derive(Clone, PartialEq, Eq)]
struct Row {
    text: String,
    anchored: bool,
}

impl Row {
    fn mask(&self, hay: &str) -> Option<String> {
        if !self.anchored {
            return hay
                .contains(self.text.as_str())
                .then(|| hay.replace(self.text.as_str(), MASK));
        }
        let step = self.text.chars().next().map_or(1, char::len_utf8);
        let mut out = None::<String>;
        let (mut copied, mut at) = (0, 0);
        while let Some(found) = hay[at..].find(self.text.as_str()) {
            let start = at + found;
            let end = start + self.text.len();
            let bytes = hay.as_bytes();
            if (start == 0 || bytes[start - 1] == b'\n')
                && (end == hay.len() || bytes[end] == b'\n')
            {
                let out = out.get_or_insert_with(String::new);
                out.push_str(&hay[copied..start]);
                out.push_str(MASK);
                copied = end;
                at = end;
            } else {
                at = start + step;
            }
        }
        let mut out = out?;
        out.push_str(&hay[copied..]);
        Some(out)
    }
}

struct LineBudget {
    seen: HashSet<Box<[u8]>>,
    count: usize,
    bytes: usize,
    max_count: usize,
    max_bytes: usize,
}

impl Default for LineBudget {
    fn default() -> Self {
        Self {
            seen: HashSet::new(),
            count: 0,
            bytes: 0,
            max_count: MAX_LINE_NEEDLES,
            max_bytes: MAX_LINE_BYTES,
        }
    }
}

impl LineBudget {
    fn reserved() -> Self {
        Self {
            max_count: MAX_LINE_NEEDLES / 2,
            max_bytes: MAX_LINE_BYTES / 2,
            ..Self::default()
        }
    }

    fn open(&mut self) {
        self.max_count = MAX_LINE_NEEDLES;
        self.max_bytes = MAX_LINE_BYTES;
    }

    fn room(&self) -> bool {
        self.count < self.max_count && self.bytes < self.max_bytes
    }

    fn wants(&self, key: &[u8]) -> bool {
        key.len() >= MIN_SECRET_LEN
            && key.len() <= self.max_bytes - self.bytes
            && varied(key)
            && !self.seen.contains(key)
    }

    fn admit(&mut self, key: &[u8]) {
        self.seen.insert(Box::from(key));
        self.count += 1;
        self.bytes += key.len();
    }
}

struct LineCursor<'a> {
    value: &'a [u8],
    text: Cow<'a, str>,
    multi: bool,
    pos: usize,
    done: bool,
    admitted: Vec<String>,
}

impl<'a> LineCursor<'a> {
    fn new(value: &'a [u8], text: Cow<'a, str>) -> Self {
        Self {
            value,
            multi: value.iter().any(|b| matches!(b, b'\n' | b'\r')),
            text,
            pos: 0,
            done: false,
            admitted: Vec::new(),
        }
    }

    fn next_line(&mut self) -> Option<&'a [u8]> {
        if self.pos > self.value.len() {
            return None;
        }
        let rest = &self.value[self.pos..];
        match rest.iter().position(|b| matches!(b, b'\n' | b'\r')) {
            Some(end) => {
                self.pos += end + 1;
                Some(&rest[..end])
            }
            None => {
                self.pos = self.value.len() + 1;
                Some(rest)
            }
        }
    }

    fn step(
        &mut self,
        budget: &mut LineBudget,
        needles: &mut Vec<String>,
        raw: &mut Vec<Box<[u8]>>,
    ) {
        while let Some(line) = self.next_line() {
            let (key, text, lossy) = match std::str::from_utf8(line) {
                Ok(text) => (text.trim().as_bytes(), Cow::Borrowed(text.trim()), false),
                Err(_) => {
                    let bytes = line.trim_ascii();
                    (bytes, String::from_utf8_lossy(bytes), true)
                }
            };
            if (!self.multi && key.len() == self.value.len()) || !budget.wants(key) {
                continue;
            }
            let mut forms: Vec<String> = FORMS.iter().map(|form| form(&text)).collect();
            forms.retain(|form| form.len() >= MIN_SECRET_LEN);
            forms.sort_unstable();
            forms.dedup();
            budget.admit(key);
            needles.extend(forms);
            if lossy {
                raw.push(Box::from(key));
            }
            self.admitted.push(text.into_owned());
            return;
        }
        self.done = true;
    }

    fn rows(&self) -> Vec<Row> {
        let whole: &str = &self.text;
        if !whole.contains(['\n', '\r']) {
            return Vec::new();
        }
        let mut rows = Vec::new();
        push_row_variants(&mut rows, whole, false);
        if whole.len() <= MAX_LINE_BYTES
            && let Some(masked) = self.masked_rows()
        {
            push_row_variants(&mut rows, &masked, true);
        }
        rows
    }

    fn masked_rows(&self) -> Option<String> {
        let admitted: HashSet<&str> = self.admitted.iter().map(String::as_str).collect();
        let mut out = String::with_capacity(self.text.len());
        let mut changed = false;
        let mut rest: &str = &self.text;
        while !rest.is_empty() {
            let end = rest.find(['\n', '\r']).unwrap_or(rest.len());
            let (segment, tail) = rest.split_at(end);
            let trimmed = segment.trim();
            if admitted.contains(trimmed) {
                let lead = segment.len() - segment.trim_start().len();
                out.push_str(&segment[..lead]);
                out.push_str(MASK);
                out.push_str(&segment[lead + trimmed.len()..]);
                changed = true;
            } else {
                out.push_str(segment);
            }
            let sep = tail.chars().next().map_or(0, char::len_utf8);
            out.push_str(&tail[..sep]);
            rest = &tail[sep..];
        }
        (changed && !out.replace(MASK, "").trim().is_empty()).then_some(out)
    }
}

fn push_row_variants(rows: &mut Vec<Row>, text: &str, anchored: bool) {
    if text.contains('\n') {
        rows.push(Row {
            text: text.to_string(),
            anchored,
        });
    }
    let normalized = if text.contains("\r\n") {
        Some(text.replace("\r\n", "\n"))
    } else if !text.contains('\n') && text.contains('\r') {
        Some(text.replace('\r', "\n"))
    } else {
        None
    };
    rows.extend(normalized.map(|text| Row { text, anchored }));
}

fn trim_row_ends(bytes: &[u8]) -> &[u8] {
    let is_end = |b: &u8| matches!(b, b'\n' | b'\r');
    let start = bytes.iter().position(|b| !is_end(b)).unwrap_or(bytes.len());
    let end = bytes
        .iter()
        .rposition(|b| !is_end(b))
        .map_or(start, |i| i + 1);
    &bytes[start..end]
}

fn varied(line: &[u8]) -> bool {
    let Some((&first, rest)) = line.split_first() else {
        return false;
    };
    let Some(&second) = rest.iter().find(|b| **b != first) else {
        return false;
    };
    rest.iter().any(|b| *b != first && *b != second)
}

fn replace_bytes(hay: &[u8], needle: &[u8]) -> Option<Vec<u8>> {
    let mut out: Option<Vec<u8>> = None;
    let (mut copied, mut at) = (0, 0);
    while let Some(found) = hay[at..].windows(needle.len()).position(|w| w == needle) {
        let start = at + found;
        let out = out.get_or_insert_with(|| Vec::with_capacity(hay.len()));
        out.extend_from_slice(&hay[copied..start]);
        out.extend_from_slice(MASK.as_bytes());
        copied = start + needle.len();
        at = copied;
    }
    let mut out = out?;
    out.extend_from_slice(&hay[copied..]);
    Some(out)
}

#[cfg(test)]
#[path = "../../tests/unit/value/redact.rs"]
mod tests;
