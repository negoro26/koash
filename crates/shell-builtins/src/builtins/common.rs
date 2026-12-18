use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::Path;
use std::path::PathBuf;

use grep_regex::{ErrorKind, RegexMatcher, RegexMatcherBuilder};
use shell_kernel::Session;
use shell_value::{
    Code, Column, Record, RecordBatch, Rows, StructuredDiagnostic, Value, hashline_bytes, record,
};

use crate::args::Args;
use crate::builtin::Signature;

pub(crate) fn check_killed(session: &Session) -> Result<(), StructuredDiagnostic> {
    if session.kill.is_killed() {
        return Err(StructuredDiagnostic::new(
            Code::Killed,
            "command killed",
            None,
            None,
        ));
    }
    Ok(())
}

pub(crate) fn resolve_path(session: &Session, raw: &str) -> PathBuf {
    let p = Path::new(raw);
    if raw.is_empty() || p.is_absolute() {
        p.to_path_buf()
    } else {
        session.cwd.join(p)
    }
}

record! {
    pub(crate) struct HashlineRow<'a> {
        file: &'a str,
        line: u64,
        hash: &'a str,
        #[text] text: &'a str,
    }
}

record! {
    struct WhatIfRow<'a> {
        action: &'a str,
        #[text] path: &'a str,
        detail: &'a str,
    }
}

pub(crate) fn what_if<'a>(plan: impl IntoIterator<Item = (&'a str, &'a str, String)>) -> Value {
    let mut rows = Rows::of::<WhatIfRow>(0);
    for (action, path, detail) in plan {
        rows.push(&WhatIfRow {
            action,
            path,
            detail: &detail,
        });
    }
    Value::from_batch(rows.finish_or_empty())
}

pub(crate) const HASHLINE_COLUMNS: &[Column] = <HashlineRow<'static> as Record>::COLUMNS;

pub(crate) fn hashline_rows(rows: usize) -> Rows {
    Rows::of::<HashlineRow>(rows)
}

pub(crate) fn is_hashline(batch: &RecordBatch) -> bool {
    batch
        .schema()
        .names()
        .eq(HASHLINE_COLUMNS.iter().map(Column::name))
}

pub(crate) fn push_hashline_row(rows: &mut Rows, file: &str, line: u64, text: &str) {
    let tag = hashline_bytes(text.as_bytes());
    rows.push(&HashlineRow {
        file,
        line,
        hash: std::str::from_utf8(&tag).unwrap_or(""),
        text,
    });
}

pub(crate) fn text_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    let body = bytes.strip_suffix(b"\n").unwrap_or(bytes);
    (!bytes.is_empty())
        .then(|| body.split(|b| *b == b'\n'))
        .into_iter()
        .flatten()
        .map(|line| line.strip_suffix(b"\r").unwrap_or(line))
}

pub(crate) fn push_hashline_rows<'a>(
    rows: &mut Rows,
    label: &str,
    first: u64,
    lines: impl Iterator<Item = &'a [u8]>,
) {
    for (offset, line) in lines.enumerate() {
        let text = String::from_utf8_lossy(line);
        push_hashline_row(rows, label, first + offset as u64, &text);
    }
}

pub(crate) fn basic_to_extended_regex(pattern: &str) -> String {
    let mut out = String::with_capacity(pattern.len() + 8);
    let mut chars = pattern.chars();
    let mut bracket_len = None::<usize>;
    while let Some(c) = chars.next() {
        if let Some(len) = bracket_len.as_mut() {
            out.push(c);
            let closes = c == ']' && *len > 0 && !(*len == 1 && out.ends_with("^]"));
            if closes {
                bracket_len = None;
            } else {
                *len += 1;
            }
            continue;
        }
        match c {
            '[' => {
                bracket_len = Some(0);
                out.push(c);
            }
            '\\' => match chars.next() {
                Some(next @ ('|' | '(' | ')' | '+' | '?' | '{' | '}')) => out.push(next),
                Some(next) => {
                    out.push('\\');
                    out.push(next);
                }
                None => out.push('\\'),
            },
            '|' | '(' | ')' | '+' | '?' | '{' | '}' => {
                out.push('\\');
                out.push(c);
            }
            _ => out.push(c),
        }
    }
    out
}

#[derive(Clone, Debug)]
pub struct Pattern {
    pub text: String,
    pub ignore_case: bool,
    pub fixed: bool,
    pub extended: bool,
    pub word: bool,
}

impl Pattern {
    pub fn matcher(&self) -> Result<RegexMatcher, StructuredDiagnostic> {
        let translated;
        let text = if self.fixed || self.extended {
            &self.text
        } else {
            translated = basic_to_extended_regex(&self.text);
            &translated
        };
        RegexMatcherBuilder::new()
            .case_insensitive(self.ignore_case)
            .fixed_strings(self.fixed)
            .word(self.word)
            .build(text)
            .map_err(|e| {
                let reason = match e.kind() {
                    ErrorKind::Regex(message) => message
                        .rsplit_once("\nerror: ")
                        .map_or(message.as_str(), |(_, reason)| reason)
                        .to_string(),
                    _ => e.to_string(),
                };
                StructuredDiagnostic::new(
                    Code::Regex,
                    format!("invalid regular expression `{}`: {reason}", self.text),
                    None,
                    None,
                )
            })
    }
}

#[derive(Clone, Debug)]
pub struct GrepPlan {
    pub pattern: Pattern,
    pub invert: bool,
    pub count: bool,
    pub window: Window,
}

pub(crate) fn usage_error(message: impl Into<String>, usage: &str) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Args, message, None, Some(format!("usage: {usage}")))
}

pub(crate) fn operands_read_stdin(sig: &'static Signature, args: &[String]) -> bool {
    Args::parse(sig, args).is_ok_and(|a| a.operands.is_empty() || a.operands.contains(&"-"))
}

pub(crate) fn kind_of(meta: &std::fs::Metadata) -> &'static str {
    if meta.is_dir() {
        "dir"
    } else if meta.is_symlink() {
        "symlink"
    } else {
        "file"
    }
}

pub(crate) fn job_index(
    session: &Session,
    arg: Option<&String>,
    default: Option<usize>,
) -> Option<usize> {
    match arg.and_then(|s| s.trim_start_matches('%').parse::<usize>().ok()) {
        Some(id) => session.jobs.iter().position(|j| j.id == id),
        None => default,
    }
}

pub(crate) fn sole_stage_only(sig: &Signature) -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Placement,
        format!("`{}` runs only as a whole foreground pipeline", sig.name),
        None,
        None,
    )
}

const CHUNK: usize = 64 * 1024;

pub(crate) trait ReadSeek: Read + Seek {}
impl<T: Read + Seek> ReadSeek for T {}

pub(crate) enum Opened {
    Seekable(File, u64),
    Memory(Cursor<Vec<u8>>),
}

impl Opened {
    pub(crate) fn seekable(meta: &std::fs::Metadata) -> bool {
        meta.is_file() && meta.len() > 0
    }

    pub(crate) fn new(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if Self::seekable(&meta) {
            return Ok(Self::Seekable(file, meta.len()));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Self::from_bytes(bytes))
    }

    pub(crate) fn from_bytes(bytes: Vec<u8>) -> Self {
        Self::Memory(Cursor::new(bytes))
    }

    pub(crate) fn with<T>(
        &mut self,
        f: impl FnOnce(&mut dyn ReadSeek, u64) -> io::Result<T>,
    ) -> io::Result<T> {
        match self {
            Self::Seekable(file, len) => f(file, *len),
            Self::Memory(cursor) => {
                let len = cursor.get_ref().len() as u64;
                f(cursor, len)
            }
        }
    }
}

pub(crate) fn last_lines_start(s: &mut dyn ReadSeek, len: u64, n: u64) -> io::Result<u64> {
    if n == 0 {
        return Ok(len);
    }
    let mut buf = vec![0u8; CHUNK];
    let mut pos = len;
    let mut seen = 0u64;
    let mut at_end = true;
    while pos > 0 {
        let take = pos.min(CHUNK as u64) as usize;
        pos -= take as u64;
        s.seek(SeekFrom::Start(pos))?;
        s.read_exact(&mut buf[..take])?;
        let mut chunk = &buf[..take];
        if at_end {
            if chunk.last() == Some(&b'\n') {
                chunk = &chunk[..take - 1];
            }
            at_end = false;
        }
        let mut limit = chunk.len();
        while let Some(at) = memchr::memrchr(b'\n', &chunk[..limit]) {
            seen += 1;
            if seen == n {
                return Ok(pos + at as u64 + 1);
            }
            limit = at;
        }
    }
    Ok(0)
}

pub(crate) fn skip_lines(s: &mut dyn ReadSeek, lines: u64) -> io::Result<u64> {
    let mut reader = BufReader::new(s);
    let mut offset = 0u64;
    let mut scratch = Vec::new();
    for _ in 0..lines {
        scratch.clear();
        let read = reader.read_until(b'\n', &mut scratch)?;
        if read == 0 {
            break;
        }
        offset += read as u64;
    }
    Ok(offset)
}

pub(crate) fn count_newlines(s: &mut dyn ReadSeek, before: u64) -> io::Result<u64> {
    s.seek(SeekFrom::Start(0))?;
    let mut reader = BufReader::with_capacity(CHUNK, s.take(before));
    let mut count = 0u64;
    loop {
        let chunk = reader.fill_buf()?;
        if chunk.is_empty() {
            return Ok(count);
        }
        count += memchr::memchr_iter(b'\n', chunk).count() as u64;
        let used = chunk.len();
        reader.consume(used);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Window {
    First(u64),
    Last(u64),
    From(u64),
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_regex_error_names_the_pattern_as_written() {
        let pattern = Pattern {
            text: r"a\|\(b".to_string(),
            ignore_case: false,
            fixed: false,
            extended: false,
            word: false,
        };
        let message = pattern.matcher().unwrap_err().to_string();
        assert!(message.contains(r"`a\|\(b`"), "{message}");
        assert!(!message.contains("a|(b"), "{message}");
    }
}
