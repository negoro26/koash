use std::fs::{self, File};
use std::io::{self, BufRead, BufReader, Cursor, Read, SeekFrom};

use shell_kernel::Session;
use shell_value::{Code, StructuredDiagnostic, Value};

use super::common::{
    ReadSeek, Window, count_newlines, hashline_rows, last_lines_start, push_hashline_rows,
    resolve_path, skip_lines, text_lines, usage_error,
};
use super::fs_ops::{describe, fail};
use crate::args::Args;
use crate::builtin::{Flag, Signature};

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
        (End::Tail, Some(from)) => from.parse().map(Window::From).map_err(|_| invalid()),
        (End::Head, _) => raw.parse().map(Window::First).map_err(|_| invalid()),
        (End::Tail, None) => raw.parse().map(Window::Last).map_err(|_| invalid()),
    }
}

fn read_fail(session: &mut Session, name: &str, label: &str, e: &io::Error) {
    fail(
        session,
        Code::Read,
        format!("{name}: error reading '{label}': {}", describe(e)),
    );
}

pub(super) fn run(
    session: &mut Session,
    sig: &'static Signature,
    end: End,
    raw_args: &[String],
    input: Value,
) -> Result<Value, StructuredDiagnostic> {
    let args = Args::parse(sig, raw_args)?;
    let key = args.last_of(&["n", "c"]).unwrap_or("n");
    let (unit, what) = if key == "c" {
        (Unit::Bytes, "bytes")
    } else {
        (Unit::Lines, "lines")
    };
    let default = DEFAULT_LINES.to_string();
    let window = parse_window(sig, end, args.value(key).unwrap_or(&default), what)?;
    let raw = args.has("raw") || matches!(unit, Unit::Bytes);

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
            let bytes = input.take().map(Value::into_raw_bytes).unwrap_or_default();
            ("standard input", Source::Memory(Cursor::new(bytes)))
        } else {
            match open(session, sig, operand) {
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
            push_hashline_rows(&mut rows, label, first, text_lines(&bytes));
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
            let mut source = Source::Memory(Cursor::new(other.into_raw_bytes()));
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

fn open(session: &mut Session, sig: &Signature, operand: &str) -> Option<Source> {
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
    match File::open(&path).and_then(|mut file| {
        if meta.is_file() {
            Ok(Source::Seekable(file, meta.len()))
        } else {
            let mut bytes = Vec::new();
            file.read_to_end(&mut bytes)?;
            Ok(Source::Memory(Cursor::new(bytes)))
        }
    }) {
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
    Seekable(File, u64),
    Memory(Cursor<Vec<u8>>),
}

impl Source {
    fn with<T>(
        &mut self,
        f: impl FnOnce(&mut dyn ReadSeek, u64) -> io::Result<T>,
    ) -> io::Result<T> {
        let len = match self {
            Source::Seekable(_, len) => *len,
            Source::Memory(cursor) => cursor.get_ref().len() as u64,
        };
        match self {
            Source::Seekable(file, _) => f(file, len),
            Source::Memory(cursor) => f(cursor, len),
        }
    }

    fn select(&mut self, unit: Unit, window: Window) -> io::Result<(u64, Vec<u8>)> {
        self.with(|s, len| select(s, len, unit, window))
    }

    fn newlines_before(&mut self, offset: u64) -> io::Result<u64> {
        self.with(|s, _| count_newlines(s, offset))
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
        (Unit::Bytes, Window::First(n)) => {
            let mut bytes = Vec::new();
            s.take(n).read_to_end(&mut bytes)?;
            return Ok((0, bytes));
        }
        (Unit::Lines, Window::First(n)) => {
            let mut reader = BufReader::new(s);
            let mut bytes = Vec::new();
            for _ in 0..n {
                if reader.read_until(b'\n', &mut bytes)? == 0 {
                    break;
                }
            }
            return Ok((0, bytes));
        }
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
