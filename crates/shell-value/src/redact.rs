use std::borrow::Cow;
use std::collections::{BTreeMap, HashSet, VecDeque};
use std::fmt::{self, Write};

const SECRET_SUFFIXES: [&str; 4] = ["_KEY", "_TOKEN", "_SECRET", "_PASSWORD"];
const MIN_SECRET_LEN: usize = 8;
const MASK: &str = "[REDACTED]";
const MAX_LINE_NEEDLES: usize = 512;
const MAX_LINE_BYTES: usize = SeenSecrets::MAX_BYTES;
const MAX_LINE_MISSES: usize = 64;

const FORMS: [fn(&str) -> String; 12] = [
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
];

#[derive(Default, Clone)]
pub struct Redactor {
    needles: Vec<String>,
    raw: Vec<Box<[u8]>>,
    rows: Vec<String>,
}

impl fmt::Debug for Redactor {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Redactor")
            .field("needles", &(self.needles.len() + self.raw.len()))
            .finish()
    }
}

#[derive(Debug, Default, Clone)]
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
        value.len() >= MIN_SECRET_LEN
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
        let mut distinct = HashSet::new();
        let mut needles = Vec::new();
        let mut raw = Vec::new();
        let mut rows = Vec::new();
        let mut cursors = Vec::new();
        for value in values {
            let value = trim_row_ends(value);
            if value.len() < MIN_SECRET_LEN || !distinct.insert(value) {
                continue;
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
        }
        let mut budget = LineBudget::default();
        'rounds: loop {
            let mut active = false;
            for cursor in cursors.iter_mut().filter(|cursor| !cursor.done) {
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
        for cursor in &cursors {
            rows.extend(cursor.rows());
        }
        needles.retain(|needle| needle.len() >= MIN_SECRET_LEN);
        Self { needles, raw, rows }.ordered()
    }

    fn ordered(mut self) -> Self {
        self.needles
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.needles.dedup();
        self.raw
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
        self.rows
            .sort_by(|a, b| b.len().cmp(&a.len()).then_with(|| a.cmp(b)));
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
        for needle in &self.rows {
            let current = masked.as_deref().unwrap_or(&text);
            if current.contains(needle.as_str()) {
                masked = Some(current.replace(needle.as_str(), MASK));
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

#[derive(Default)]
struct LineBudget {
    seen: HashSet<Box<[u8]>>,
    count: usize,
    bytes: usize,
}

impl LineBudget {
    fn room(&self) -> bool {
        self.count < MAX_LINE_NEEDLES && self.bytes < MAX_LINE_BYTES
    }

    fn wants(&self, key: &[u8]) -> bool {
        key.len() >= MIN_SECRET_LEN
            && key.len() <= MAX_LINE_BYTES - self.bytes
            && varied(key)
            && !self.seen.contains(key)
    }

    fn take(&mut self, key: &[u8], count: usize, bytes: usize) -> bool {
        if self.count + count > MAX_LINE_NEEDLES || self.bytes + bytes > MAX_LINE_BYTES {
            return false;
        }
        self.seen.insert(Box::from(key));
        self.count += count;
        self.bytes += bytes;
        true
    }
}

struct LineCursor<'a> {
    value: &'a [u8],
    text: Cow<'a, str>,
    multi: bool,
    pos: usize,
    misses: usize,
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
            misses: 0,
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
            let raw_cost = if lossy { key.len() } else { 0 };
            let bytes = forms.iter().map(String::len).sum::<usize>() + raw_cost;
            if !budget.take(key, forms.len() + usize::from(lossy), bytes) {
                self.misses += 1;
                if self.misses >= MAX_LINE_MISSES {
                    break;
                }
                continue;
            }
            needles.extend(forms);
            if lossy {
                raw.push(Box::from(key));
            }
            self.admitted.push(text.into_owned());
            return;
        }
        self.done = true;
    }

    fn rows(&self) -> Vec<String> {
        let whole: &str = &self.text;
        if !whole.contains('\n') {
            return Vec::new();
        }
        let mut rows = Vec::new();
        with_lf_variant(&mut rows, whole.to_string());
        let mut lines: Vec<&String> = self.admitted.iter().collect();
        lines.sort_by_key(|line| std::cmp::Reverse(line.len()));
        let mut mixed = whole.to_string();
        for line in lines {
            mixed = mixed.replace(line.as_str(), MASK);
        }
        if mixed != whole && !mixed.replace(MASK, "").trim().is_empty() {
            with_lf_variant(&mut rows, mixed);
        }
        rows
    }
}

fn with_lf_variant(rows: &mut Vec<String>, text: String) {
    if text.contains("\r\n") {
        rows.push(text.replace("\r\n", "\n"));
    }
    rows.push(text);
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
mod tests {
    use super::*;

    fn redactor() -> Redactor {
        Redactor::from_env(&BTreeMap::from([
            ("API_TOKEN".into(), "s3cr3t-value".into()),
            ("SHORT_KEY".into(), "short".into()),
            ("PLAIN".into(), "not-a-secret-name".into()),
        ]))
    }

    #[test]
    fn a_secret_is_masked_in_text_bytes_and_json_but_nothing_else_is() {
        let r = redactor();
        assert_eq!(
            r.text("a s3cr3t-value b short not-a-secret-name"),
            "a [REDACTED] b short not-a-secret-name"
        );
        assert_eq!(
            r.bytes(b"x s3cr3t-valuey s3cr3t-value".to_vec()),
            b"x [REDACTED]y [REDACTED]"
        );
        assert_eq!(
            r.json_text(r#"{"s3cr3t-value":["s3cr3t-value",1]}"#),
            r#"{"[REDACTED]":["[REDACTED]",1]}"#
        );
    }

    #[test]
    fn a_secret_with_json_escapes_is_masked_inside_json_text() {
        let r = Redactor::from_env(&BTreeMap::from([(
            "A_TOKEN".into(),
            "pa\"ss\\word1".into(),
        )]));
        let raw = serde_json::json!({"k": "pa\"ss\\word1"}).to_string();
        assert_eq!(r.json_text(&raw), r#"{"k":"[REDACTED]"}"#);
    }

    #[test]
    fn a_secret_is_masked_in_every_form_the_serializers_write_it() {
        let secret = "-----BEGIN-----\nab\"cd\\ef|gh\t-----END-----";
        let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
        let json = serde_json::to_string(secret)
            .unwrap()
            .trim_matches('"')
            .to_string();
        for written in [
            secret.to_string(),
            json,
            secret.replace('"', "\"\""),
            secret
                .replace('\\', "\\\\")
                .replace('|', "\\|")
                .replace('\n', " "),
            secret
                .replace('\\', "\\\\")
                .replace('\n', "\\n")
                .replace('\t', "\\t"),
        ] {
            let line = format!("x={written};");
            assert_eq!(r.text(&line), "x=[REDACTED];", "{line}");
        }
    }

    #[test]
    fn every_line_of_a_multi_line_secret_is_masked_on_its_own() {
        let r = Redactor::from_env(&BTreeMap::from([(
            "K_KEY".into(),
            "-----BEGIN-----\nabcdefgh1\nxy\nijklmnop2\r\n".into(),
        )]));
        assert_eq!(
            r.text("a: abcdefgh1 b: ijklmnop2 c: xy"),
            "a: [REDACTED] b: [REDACTED] c: xy"
        );
    }

    #[test]
    fn a_secret_of_a_hundred_thousand_lines_builds_a_bounded_needle_set() {
        let secret: String = (0..100_000).map(|n| format!("line-{n:08}\n")).collect();
        let started = std::time::Instant::now();
        let r = Redactor::from_env(&BTreeMap::from([("BIG_KEY".into(), secret.clone())]));
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert!(r.needles.len() < 1024, "{} needles", r.needles.len());
        assert!(r.needles.iter().any(|needle| needle == secret.trim_end()));
        assert_eq!(r.text("x line-00000000 y"), "x [REDACTED] y");
    }

    #[test]
    fn blank_and_padding_lines_are_not_needles_and_a_trimmed_line_is() {
        let secret = format!("{}\n  abcdefgh12  \nabcdefgh12\n", " ".repeat(12));
        let r = Redactor::from_env(&BTreeMap::from([("PAD_KEY".into(), secret)]));
        let padded = format!("a{}b", " ".repeat(12));
        assert_eq!(r.text(&padded), padded);
        assert_eq!(r.text("x abcdefgh12 y"), "x [REDACTED] y");
    }

    #[test]
    fn a_line_with_invalid_bytes_is_masked_in_raw_output() {
        let secret = b"first-\xff-line-aaaa\nsecond-\xfe-line-bbbb\n";
        let r = Redactor::from_values([secret.as_slice()]);
        assert_eq!(
            r.bytes(b"x first-\xff-line-aaaa y".to_vec()),
            b"x [REDACTED] y"
        );
    }

    #[test]
    fn short_rows_of_a_crlf_secret_are_masked_without_eating_the_row_end() {
        let r = Redactor::from_values([b"zqx\r\nwvu\r\ncte\r\nvrk\r\n".as_slice()]);
        assert_eq!(
            r.joined_rows("line\nzqx\nwvu\ncte\nvrk\nafter\n".to_string()),
            "line\n[REDACTED]\nafter\n"
        );
    }

    #[test]
    fn a_large_junk_secret_does_not_starve_the_line_needles_of_a_real_one() {
        let junk: String = (0..600).map(|n| format!("junk-line-{n:06}\n")).collect();
        let real = "-----BEGIN-----\nrealline-aaaa1\nrealline-bbbb2\n-----END-----\n";
        let r = Redactor::from_values([junk.as_bytes(), real.as_bytes()]);
        assert_eq!(
            r.text("a realline-aaaa1 b realline-bbbb2 c"),
            "a [REDACTED] b [REDACTED] c"
        );
    }

    #[test]
    fn scanning_a_value_of_one_repeated_line_is_bounded() {
        let secret = "repeated-line-0\n".repeat(2_000_000);
        let (mut budget, mut needles, mut raw) = (LineBudget::default(), Vec::new(), Vec::new());
        let mut cursor = LineCursor::new(secret.as_bytes(), Cow::Borrowed(&secret));
        let started = std::time::Instant::now();
        while !cursor.done {
            cursor.step(&mut budget, &mut needles, &mut raw);
        }
        assert!(started.elapsed() < std::time::Duration::from_secs(5));
        assert_eq!(needles, ["repeated-line-0"]);
    }

    #[test]
    fn a_mask_never_eats_the_row_end_around_a_secret() {
        let r = Redactor::from_values([b"\nzqx\nwvu\ncte\nvrk\n".as_slice()]);
        assert_eq!(
            r.bytes(b"before\nzqx\nwvu\ncte\nvrk\nafter".to_vec()),
            b"before\n[REDACTED]\nafter"
        );
        assert_eq!(
            r.joined_rows("-----\nzqx\nwvu\ncte\nvrk\nafter\n".to_string()),
            "-----\n[REDACTED]\nafter\n"
        );
    }

    #[test]
    fn the_short_lines_of_a_mixed_secret_are_masked_once_its_long_lines_are() {
        let r = Redactor::from_values([b"user\nLongPassword123\nok".as_slice()]);
        let cells = r.text("user\nLongPassword123\nok");
        assert_eq!(cells, "[REDACTED]");
        let rows = ["user", &r.text("LongPassword123"), "ok", "next"].join("\n");
        assert_eq!(r.joined_rows(rows), "[REDACTED]\nnext");
    }

    #[test]
    fn a_line_of_fewer_than_three_distinct_bytes_is_not_a_needle() {
        let r = Redactor::from_values([b"--------\n========\nrealline-aaaa1\n".as_slice()]);
        assert_eq!(r.text("--------=========="), "--------==========");
        assert_eq!(r.text("x realline-aaaa1"), "x [REDACTED]");
    }

    #[test]
    fn a_number_that_prints_as_a_secret_is_masked_in_json_and_others_stay() {
        let r = Redactor::from_env(&BTreeMap::from([("DB_PASSWORD".into(), "48151623".into())]));
        let mut value = serde_json::json!([48151623, 4815162, "48151623"]);
        r.json(&mut value);
        assert_eq!(
            value,
            serde_json::json!(["[REDACTED]", 4815162, "[REDACTED]"])
        );
    }

    #[test]
    fn json_without_a_secret_keeps_its_original_text() {
        let r = redactor();
        let original = r#"{"b":1,"a":18446744073709551617}"#;
        assert_eq!(r.json_text(original), original);
        assert!(matches!(r.json_text(original), Cow::Borrowed(_)));
    }

    #[test]
    fn json_whose_number_text_holds_a_secret_never_comes_back_verbatim() {
        let r = Redactor::from_env(&BTreeMap::from([(
            "DB_PASSWORD".into(),
            "18446744073709551617".into(),
        )]));
        assert!(
            !r.json_text(r#"{"a":18446744073709551617}"#)
                .contains("18446744073709551617")
        );
    }

    fn masked_when_written_as(secret: &str, written: &[&str]) {
        let r = Redactor::from_env(&BTreeMap::from([("K_KEY".into(), secret.into())]));
        for form in written {
            assert_eq!(r.text(&format!("x={form};")), "x=[REDACTED];", "{form}");
            assert_eq!(
                r.bytes(format!("x={form};").into_bytes()),
                b"x=[REDACTED];",
                "{form}"
            );
        }
    }

    #[test]
    fn a_secret_is_masked_in_the_quoting_the_shell_writes_it_in() {
        masked_when_written_as(
            "ab$cd`ef\"gh!ij'kl mn\\op",
            &[
                r#"ab\$cd\`ef\"gh!ij'kl mn\\op"#,
                r#"ab$cd`ef"gh!ij'\''kl mn\op"#,
                r#"ab\$cd\`ef\"gh\!ij\'kl\ mn\\op"#,
            ],
        );
        masked_when_written_as(
            "ab\tcd'ef\\gh\u{1}ij\u{80}k",
            &[
                "ab\\tcd\\'ef\\\\gh\\001ij\u{80}k",
                "ab\\tcd\\'ef\\\\gh\\001ij\\302\\200k",
            ],
        );
        masked_when_written_as(
            "stra\u{df}e-\u{1f600}-secret",
            &["stra\\u00dfe-\\ud83d\\ude00-secret"],
        );
        masked_when_written_as("line-one\nline-two\\x", &["line-one\\nline-two\\x"]);
    }

    #[test]
    fn a_form_that_shrinks_below_the_minimum_is_not_a_needle() {
        let carriage_returns =
            Redactor::from_env(&BTreeMap::from([("X_TOKEN".into(), "\r".repeat(8))]));
        assert_eq!(carriage_returns.bytes(b"plain".to_vec()), b"plain");
        assert_eq!(carriage_returns.text("plain"), "plain");
        let padded = Redactor::from_env(&BTreeMap::from([(
            "X_TOKEN".into(),
            "ab\r\r\r\r\r\r".into(),
        )]));
        assert_eq!(padded.text("ab cab"), "ab cab");
    }

    #[test]
    fn the_longest_needle_goes_first_so_a_shorter_one_cannot_split_it() {
        let both = Redactor::from_values([&b"abcdefgh"[..], &b"abcdefghij"[..]]);
        assert_eq!(both.text("abcdefghij abcdefgh"), "[REDACTED] [REDACTED]");
        assert_eq!(both.overhang(), 9);
    }

    #[test]
    fn a_value_that_is_not_utf8_is_masked_as_bytes_and_as_the_text_koa_decodes_it_to() {
        let r = Redactor::from_values([&b"\xffraw-secret-bytes"[..]]);
        assert_eq!(
            r.bytes(b"x=\xffraw-secret-bytes;".to_vec()),
            b"x=[REDACTED];"
        );
        assert_eq!(r.text("x=\u{fffd}raw-secret-bytes;"), "x=[REDACTED];");
    }

    #[test]
    fn a_name_that_is_not_an_identifier_still_marks_a_secret() {
        assert!(Redactor::is_secret(b"my-svc_token", b"12345678"));
        assert!(Redactor::is_secret(b"\xffa_PASSWORD", b"12345678"));
        assert!(!Redactor::is_secret(b"TOKEN", b"12345678"));
        assert!(!Redactor::is_secret(b"A_TOKEN", b"1234567"));
    }

    #[test]
    fn debug_output_names_the_needle_count_and_never_a_secret() {
        let shown = format!("{:?}", redactor());
        assert!(!shown.contains("s3cr3t"), "{shown}");
        assert!(shown.contains("needles"), "{shown}");
    }

    #[test]
    fn remembered_secrets_are_capped_by_count_and_by_bytes_dropping_the_oldest() {
        let values: Vec<String> = (0..SeenSecrets::MAX_VALUES + 5)
            .map(|n| format!("value-{n:04}"))
            .collect();
        let mut seen = SeenSecrets::default();
        seen.remember(values.iter().map(|v| v.as_bytes()));
        let kept: Vec<&[u8]> = seen.iter().collect();
        assert_eq!(kept.len(), SeenSecrets::MAX_VALUES);
        assert_eq!(kept[0], b"value-0005");
        assert_eq!(kept.last(), Some(&&b"value-0260"[..]));

        let big = vec![b'x'; SeenSecrets::MAX_BYTES / 2 + 1];
        let other = vec![b'y'; SeenSecrets::MAX_BYTES / 2 + 1];
        let mut seen = SeenSecrets::default();
        seen.remember([&big[..], &other[..]]);
        assert_eq!(seen.iter().collect::<Vec<_>>(), [&other[..]]);
    }

    #[test]
    fn remembering_a_value_twice_keeps_one_copy_in_its_first_place() {
        let mut seen = SeenSecrets::default();
        seen.remember([
            &b"first-value"[..],
            &b"second-value"[..],
            &b"first-value"[..],
        ]);
        seen.remember([&b"second-value"[..], &b"third-value"[..]]);
        assert_eq!(
            seen.iter().collect::<Vec<_>>(),
            [
                &b"first-value"[..],
                &b"second-value"[..],
                &b"third-value"[..]
            ]
        );
    }
}
