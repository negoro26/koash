use std::fs::{self, File};
use std::io::{self, SeekFrom};

use shell_core::Session;
use shell_core::value::{Code, StructuredDiagnostic, Value};

use super::common::{
    Opened, ReadSeek, Window, count_newlines, hashline_rows, last_lines_start, push_hashline_rows,
    raw_lines, resolve_path, skip_lines, usage_error,
};
use super::fs_ops::{describe, fail};
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, ReadBound, Signature};

const DEFAULT_LINES: u64 = 10;

pub(super) const FLAGS: [Flag; 5] = [
    Flag::valued('n', "lines", "number of lines").numeric(),
    Flag::valued('c', "bytes", "number of bytes; the output is raw"),
    Flag::switch('r', "raw", "byte-exact output instead of Hashline rows"),
    Flag::switch('q', "quiet", "never print file name headers"),
    Flag::switch('v', "verbose", "always print file name headers"),
];

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum End {
    Head,
    Tail,
}

#[derive(Clone, Copy)]
enum Unit {
    Lines,
    Bytes,
}

fn suffix_multiplier(suffix: &str) -> Option<u64> {
    let mult = match suffix {
        "" => 1,
        "b" => 512,
        "kB" => 1_000,
        "K" | "KiB" => 1_024,
        "MB" => 1_000_u64.pow(2),
        "M" | "MiB" => 1_024_u64.pow(2),
        "GB" => 1_000_u64.pow(3),
        "G" | "GiB" => 1_024_u64.pow(3),
        "TB" => 1_000_u64.pow(4),
        "T" | "TiB" => 1_024_u64.pow(4),
        "PB" => 1_000_u64.pow(5),
        "P" | "PiB" => 1_024_u64.pow(5),
        "EB" => 1_000_u64.pow(6),
        "E" | "EiB" => 1_024_u64.pow(6),
        _ => return None,
    };
    Some(mult)
}

fn parse_count(raw: &str) -> Option<u64> {
    let split = raw
        .bytes()
        .position(|b| !b.is_ascii_digit())
        .unwrap_or(raw.len());
    let (digits, suffix) = raw.split_at(split);
    let mult = suffix_multiplier(suffix)?;
    if digits.is_empty() {
        return (!suffix.is_empty()).then_some(mult);
    }
    digits.parse::<u64>().ok()?.checked_mul(mult)
}

fn parse_window(
    sig: &Signature,
    end: End,
    raw: &str,
    what: &str,
) -> Result<Window, StructuredDiagnostic> {
    let invalid = || {
        usage_error(
            format!("{}: invalid number of {what}: '{raw}'", sig.name),
            &format!("{} [-n N | -c N] [FILE]...", sig.name),
        )
    };
    match (end, raw.strip_prefix('+')) {
        (End::Tail, Some(from)) => parse_count(from).map(Window::From).ok_or_else(invalid),
        (End::Head, Some(rest)) if rest.starts_with(|c: char| c.is_ascii_digit()) => {
            parse_count(rest).map(Window::First).ok_or_else(invalid)
        }
        (End::Head, _) => parse_count(raw).map(Window::First).ok_or_else(invalid),
        (End::Tail, None) => parse_count(raw.strip_prefix('-').unwrap_or(raw))
            .map(Window::Last)
            .ok_or_else(invalid),
    }
}

fn read_fail(session: &mut Session, name: &str, label: &str, e: &io::Error) {
    fail(
        session,
        Code::Read,
        format!("{name}: error reading '{label}': {}", describe(e)),
    );
}

fn selection(
    sig: &Signature,
    end: End,
    args: &Args,
) -> Result<(Unit, Window), StructuredDiagnostic> {
    let key = args.last_of(&["n", "c"]).unwrap_or("n");
    let (unit, what) = if key == "c" {
        (Unit::Bytes, "bytes")
    } else {
        (Unit::Lines, "lines")
    };
    let default = DEFAULT_LINES.to_string();
    parse_window(sig, end, args.value(key).unwrap_or(&default), what).map(|window| (unit, window))
}

fn first(unit: Unit, n: u64) -> ReadBound {
    match unit {
        Unit::Bytes => ReadBound::Bytes(n),
        Unit::Lines => ReadBound::Lines(n),
    }
}

fn bound(unit: Unit, window: Window) -> Option<ReadBound> {
    match window {
        Window::First(n) => Some(first(unit, n)),
        Window::Last(_) | Window::From(_) => None,
    }
}

pub(super) fn trims_from_end(sig: &'static Signature, raw_args: &[String]) -> Option<String> {
    if let Some(spelling) = Args::unknown_option(sig, raw_args) {
        return Some(spelling);
    }
    let args = Args::parse(sig, raw_args).ok()?;
    let key = args.last_of(&["n", "c"])?;
    let value = args.value(key)?;
    value
        .strip_prefix('-')
        .is_some_and(|rest| parse_count(rest).is_some())
        .then(|| format!("-{key} {value}"))
}

pub(super) fn head_read_bound(sig: &'static Signature, raw_args: &[String]) -> Option<ReadBound> {
    Args::parse(sig, raw_args)
        .ok()
        .and_then(|args| selection(sig, End::Head, &args).ok())
        .and_then(|(unit, window)| bound(unit, window))
        .or(Some(ReadBound::Bytes(0)))
}

pub(super) fn run(
    session: &mut Session,
    sig: &'static Signature,
    end: End,
    raw_args: &[String],
    input: Value,
) -> Result<Value, StructuredDiagnostic> {
    let args = Args::parse(sig, raw_args)?;
    let (unit, window) = selection(sig, end, &args)?;
    let raw = args.has("raw") || matches!(unit, Unit::Bytes) || session.fds.wants_text();

    if args.operands.is_empty() {
        return from_input(input, unit, window);
    }

    let named = args.operands.len() > 1;
    let headers = args.has("verbose") || (named && !args.has("quiet"));
    let mut input = Some(input);
    let mut out = Vec::new();
    let mut rows = hashline_rows(0);
    let mut printed = 0usize;
    for operand in &args.operands {
        let (label, mut source) = if *operand == "-" {
            let bytes = input.take().map(Value::into_text_bytes).unwrap_or_default();
            ("standard input", Source::Opened(Opened::from_bytes(bytes)))
        } else {
            match open(session, sig, operand, bound(unit, window)) {
                Some(source) => (*operand, source),
                None => continue,
            }
        };
        let (start, bytes) = match source.select(unit, window) {
            Ok(selected) => selected,
            Err(e) => {
                read_fail(session, sig.name, label, &e);
                continue;
            }
        };
        if raw {
            if headers {
                if printed > 0 {
                    out.push(b'\n');
                }
                out.extend_from_slice(format!("==> {label} <==\n").as_bytes());
            }
            out.extend_from_slice(&bytes);
        } else {
            let first = match window {
                Window::First(_) => 1,
                Window::From(n) => n.max(1),
                Window::Last(_) => match source.newlines_before(start) {
                    Ok(count) => count + 1,
                    Err(e) => {
                        read_fail(session, sig.name, label, &e);
                        continue;
                    }
                },
            };
            push_hashline_rows(&mut rows, label, first, raw_lines(&bytes));
        }
        printed += 1;
    }
    Ok(if raw {
        Value::from_bytes(out)
    } else {
        Value::from_batch(rows.finish())
    })
}

fn from_input(input: Value, unit: Unit, window: Window) -> Result<Value, StructuredDiagnostic> {
    match input {
        Value::Empty => Ok(Value::Empty),
        Value::Batch(mut batch) if matches!(unit, Unit::Lines) => {
            match window {
                Window::First(n) => batch.truncate_rows(to_usize(n)),
                Window::Last(n) => batch.tail_rows(to_usize(n)),
                Window::From(n) => {
                    let skipped = to_usize(n.saturating_sub(1));
                    batch.tail_rows(batch.nrows().saturating_sub(skipped));
                }
            }
            Ok(Value::from_batch(batch))
        }
        other => {
            let mut source = Opened::from_bytes(other.into_text_bytes());
            let (_, bytes) = source
                .select(unit, window)
                .map_err(|e| StructuredDiagnostic::from_io(Code::Read, &e, None))?;
            Ok(Value::from_bytes(bytes))
        }
    }
}

fn to_usize(n: u64) -> usize {
    usize::try_from(n).unwrap_or(usize::MAX)
}

fn cannot_open(session: &mut Session, name: &str, operand: &str, e: &io::Error) {
    fail(
        session,
        Code::Read,
        format!(
            "{name}: cannot open '{operand}' for reading: {}",
            describe(e)
        ),
    );
}

fn open(
    session: &mut Session,
    sig: &Signature,
    operand: &str,
    bound: Option<ReadBound>,
) -> Option<Source> {
    let path = resolve_path(session, operand);
    let meta = match fs::metadata(&path) {
        Ok(meta) => meta,
        Err(e) => {
            cannot_open(session, sig.name, operand, &e);
            return None;
        }
    };
    if meta.is_dir() {
        fail(
            session,
            Code::Read,
            format!("{}: error reading '{operand}': Is a directory", sig.name),
        );
        return None;
    }
    let source = match bound {
        Some(bound) if !Opened::seekable(&meta) => {
            File::open(&path).map(|file| Source::Stream(file, bound))
        }
        _ => File::open(&path)
            .and_then(Opened::from_file)
            .map(Source::Opened),
    };
    match source {
        Ok(source) => {
            session.record_read(&path);
            Some(source)
        }
        Err(e) => {
            cannot_open(session, sig.name, operand, &e);
            None
        }
    }
}

enum Source {
    Opened(Opened),
    Stream(File, ReadBound),
}

impl Source {
    fn select(&mut self, unit: Unit, window: Window) -> io::Result<(u64, Vec<u8>)> {
        match self {
            Source::Opened(opened) => opened.select(unit, window),
            Source::Stream(file, bound) => bound.read(file).map(|bytes| (0, bytes)),
        }
    }

    fn newlines_before(&mut self, offset: u64) -> io::Result<u64> {
        match self {
            Source::Opened(opened) => opened.with(|s, _| count_newlines(s, offset)),
            Source::Stream(..) => Ok(0),
        }
    }
}

impl Opened {
    fn select(&mut self, unit: Unit, window: Window) -> io::Result<(u64, Vec<u8>)> {
        self.with(|s, len| select(s, len, unit, window))
    }
}

fn select(
    s: &mut dyn ReadSeek,
    len: u64,
    unit: Unit,
    window: Window,
) -> io::Result<(u64, Vec<u8>)> {
    s.seek(SeekFrom::Start(0))?;
    let start = match (unit, window) {
        (_, Window::First(n)) => return first(unit, n).read(s).map(|bytes| (0, bytes)),
        (Unit::Bytes, Window::Last(n)) => len.saturating_sub(n),
        (Unit::Bytes, Window::From(n)) => n.saturating_sub(1).min(len),
        (Unit::Lines, Window::Last(n)) => last_lines_start(s, len, n)?,
        (Unit::Lines, Window::From(n)) => skip_lines(s, n.saturating_sub(1))?,
    };
    s.seek(SeekFrom::Start(start))?;
    let mut bytes = Vec::new();
    s.read_to_end(&mut bytes)?;
    Ok((start, bytes))
}

pub(super) fn select_lines(
    s: &mut dyn ReadSeek,
    len: u64,
    window: Window,
) -> io::Result<(u64, Vec<u8>)> {
    select(s, len, Unit::Lines, window)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_count_supports_gnu_suffixes_and_rejects_overflow() {
        assert_eq!(parse_count("0"), Some(0));
        assert_eq!(parse_count("42"), Some(42));
        assert_eq!(parse_count("b"), Some(512));
        assert_eq!(parse_count("2b"), Some(1_024));
        assert_eq!(parse_count("kB"), Some(1_000));
        assert_eq!(parse_count("K"), Some(1_024));
        assert_eq!(parse_count("3KiB"), Some(3_072));
        assert_eq!(parse_count("2MB"), Some(2_000_000));
        assert_eq!(parse_count("2M"), Some(2 * 1_024 * 1_024));
        assert_eq!(parse_count("2MiB"), Some(2 * 1_024 * 1_024));
        assert_eq!(parse_count("4GB"), Some(4_000_000_000));
        assert_eq!(parse_count("4G"), Some(4 * 1_024_u64.pow(3)));
        assert_eq!(parse_count("4GiB"), Some(4 * 1_024_u64.pow(3)));
        assert_eq!(parse_count("T"), Some(1_024_u64.pow(4)));
        assert_eq!(parse_count("TB"), Some(1_000_u64.pow(4)));
        assert_eq!(parse_count("TiB"), Some(1_024_u64.pow(4)));
        assert_eq!(parse_count("P"), Some(1_024_u64.pow(5)));
        assert_eq!(parse_count("PB"), Some(1_000_u64.pow(5)));
        assert_eq!(parse_count("PiB"), Some(1_024_u64.pow(5)));
        assert_eq!(parse_count("15E"), Some(15 * 1_024_u64.pow(6)));
        assert_eq!(parse_count("EB"), Some(1_000_u64.pow(6)));
        assert_eq!(parse_count("EiB"), Some(1_024_u64.pow(6)));
        assert_eq!(parse_count("16E"), None);
        assert_eq!(parse_count("19EB"), None);
        assert_eq!(parse_count(""), None);
        assert_eq!(parse_count("1x"), None);
        assert_eq!(parse_count("+K"), None);
    }

    #[test]
    fn trims_from_end_detects_negative_suffixed_counts() {
        static SIG: Signature = Signature {
            name: "head",
            flags: &FLAGS,
            ..Signature::BASE
        };
        let args = ["-c".to_string(), "-1K".to_string()];
        assert_eq!(trims_from_end(&SIG, &args).as_deref(), Some("-c -1K"));
        let bad = ["-c".to_string(), "-1Z".to_string()];
        assert_eq!(trims_from_end(&SIG, &bad), None);
    }
}
