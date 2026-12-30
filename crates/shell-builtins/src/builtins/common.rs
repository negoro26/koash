use std::fs::File;
use std::io::{self, BufRead, BufReader, Cursor, Read, Seek, SeekFrom};
use std::path::PathBuf;

use shell_core::Session;
use shell_core::value::{
    Code, Column, Datum, Line, Record, RecordBatch, Rows, StructuredDiagnostic, Value, record,
};

use super::line_matcher::{LineMatcher, LineMatcherBuilder};
use shell_core::exec::args::Args;
use shell_core::exec::builtin::Signature;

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
    session.resolve_path(raw)
}

pub(crate) enum OperandRead {
    Bytes(Vec<u8>),
    File(File),
}

pub(crate) fn open_file_operand(session: &mut Session, operand: &str) -> io::Result<File> {
    let path = resolve_path(session, operand);
    let file = File::open(&path)?;
    session.record_read(&path);
    Ok(file)
}

pub(crate) fn open_guarded_operand(
    session: &mut Session,
    operand: &str,
) -> io::Result<OperandRead> {
    let path = resolve_path(session, operand);
    let opened = match super::dry_read::read_guarded(session, &path)? {
        Some(bytes) => OperandRead::Bytes(bytes),
        None => OperandRead::File(File::open(&path)?),
    };
    session.record_read(&path);
    Ok(opened)
}

pub(crate) fn read_operand(
    session: &mut Session,
    operand: &str,
    guarded: bool,
) -> io::Result<(PathBuf, Vec<u8>)> {
    let path = resolve_path(session, operand);
    let bytes = if guarded && let Some(bytes) = super::dry_read::read_guarded(session, &path)? {
        bytes
    } else {
        std::fs::read(&path)?
    };
    session.record_read(&path);
    Ok((path, bytes))
}

pub(crate) fn metadata_operand(
    session: &mut Session,
    operand: &str,
    follow: bool,
) -> io::Result<(PathBuf, std::fs::Metadata)> {
    let path = resolve_path(session, operand);
    let meta = if follow {
        std::fs::metadata(&path)?
    } else {
        std::fs::symlink_metadata(&path)?
    };
    session.record_read(&path);
    Ok((path, meta))
}

record! {
    pub(crate) struct HashlineRow<'a> {
        file: &'a str,
        line: u64,
        hash: &'a str,
        #[text] text: Line<'a>,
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

pub(crate) fn push_hashline_line(rows: &mut Rows, file: &str, line: u64, text: Line<'_>) {
    let tag = text.tag();
    rows.push(&HashlineRow {
        file,
        line,
        hash: std::str::from_utf8(&tag).unwrap_or(""),
        text,
    });
}

pub(super) enum RowText {
    Cells,
    Printed(Vec<u8>),
}

pub(super) fn row_text(batch: &RecordBatch) -> Option<RowText> {
    let schema = batch.schema();
    let Some(form) = schema.text_form() else {
        let one_line = |col| {
            batch
                .rows()
                .all(|row| !matches!(row.get(col), Datum::Str(text) if text.contains('\n')))
        };
        return schema
            .text_column()
            .is_none_or(one_line)
            .then_some(RowText::Cells);
    };
    schema.text_column()?;
    let mut printed = Vec::new();
    form(batch, &mut printed);
    (raw_lines(&printed).count() == batch.nrows()).then_some(RowText::Printed(printed))
}

pub(crate) fn raw_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    bytes.split_inclusive(|b| *b == b'\n')
}

pub(crate) fn text_lines(bytes: &[u8]) -> impl Iterator<Item = &[u8]> {
    raw_lines(bytes).map(|line| {
        let line = line.strip_suffix(b"\n").unwrap_or(line);
        line.strip_suffix(b"\r").unwrap_or(line)
    })
}

pub(crate) fn push_hashline_rows<'a>(
    rows: &mut Rows,
    label: &str,
    first: u64,
    lines: impl Iterator<Item = &'a [u8]>,
) {
    for (offset, raw) in lines.enumerate() {
        push_hashline_line(rows, label, first + offset as u64, Line::new(raw));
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
    pub(crate) fn matcher(&self) -> Result<LineMatcher, StructuredDiagnostic> {
        let translated;
        let text = if self.fixed || self.extended {
            &self.text
        } else {
            translated = basic_to_extended_regex(&self.text);
            &translated
        };
        LineMatcherBuilder {
            ignore_case: self.ignore_case,
            fixed: self.fixed,
            word: self.word,
        }
        .build(text)
        .map_err(|message| {
            StructuredDiagnostic::new(
                Code::Regex,
                shell_core::exec::cond::regex_error(&self.text, &message),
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

pub(super) fn letters<'a>(args: &'a [String], known: &str) -> Result<(String, &'a [String]), char> {
    let mut given = String::new();
    let mut rest = args;
    while let [word, after @ ..] = rest
        && let Some(flags) = word.strip_prefix('-').filter(|flags| !flags.is_empty())
    {
        rest = after;
        if flags == "-" {
            break;
        }
        if let Some(unknown) = flags.chars().find(|flag| !known.contains(*flag)) {
            return Err(unknown);
        }
        given.push_str(flags);
    }
    Ok((given, rest))
}

/// Where the named column is, or an error that lists the ones there are. A table without any
/// column holds no rows, so there every name is fine and the answer is `None`.
pub(crate) fn find_column(
    batch: &RecordBatch,
    name: &str,
) -> Result<Option<usize>, StructuredDiagnostic> {
    let found = batch.col_index(name);
    if found.is_some() || batch.ncols() == 0 {
        return Ok(found);
    }
    let names: Vec<&str> = batch.schema().names().collect();
    Err(StructuredDiagnostic::new(
        Code::Args,
        format!("no column named `{name}`, only {}", names.join(", ")),
        None,
        None,
    ))
}

pub(crate) fn find_columns<S: AsRef<str>>(
    batch: &RecordBatch,
    names: &[S],
) -> Result<Vec<usize>, StructuredDiagnostic> {
    names
        .iter()
        .filter_map(|name| find_column(batch, name.as_ref()).transpose())
        .collect()
}

pub(crate) fn usage_error(message: impl Into<String>, usage: &str) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Args, message, None, Some(format!("usage: {usage}")))
}

pub(crate) fn all_digits(text: &str) -> bool {
    !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit())
}

pub(crate) fn parse_digits(text: &str) -> Option<u64> {
    all_digits(text).then(|| text.parse().ok()).flatten()
}

pub(crate) fn format_option_line(name: &str, on: bool, width: usize) -> String {
    format!("{name:<width$}\t{}\n", if on { "on" } else { "off" })
}

pub(crate) fn format_set_option_cmd(name: &str, on: bool) -> String {
    format!("set {}o {name}\n", if on { '-' } else { '+' })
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
        Some(id) => session
            .jobs
            .live()
            .iter()
            .position(|j| j.id == id && !j.disowned),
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

    pub(crate) fn from_file(mut file: File) -> io::Result<Self> {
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

impl Window {
    pub fn is_empty(self) -> bool {
        matches!(self, Window::First(0) | Window::Last(0))
    }
}

#[cfg(test)]
#[path = "../../tests/unit/builtins/common.rs"]
mod tests;
