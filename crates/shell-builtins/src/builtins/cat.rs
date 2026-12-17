use std::fs::File;
use std::io::{self, Cursor, Read, SeekFrom};
use std::path::Path;

use shell_kernel::Session;
use shell_value::{Code, StructuredDiagnostic, Value};

use super::common::{
    GrepPlan, HASHLINE_COLUMNS, ReadSeek, Window, count_newlines, hashline_rows,
    operands_read_stdin, push_hashline_rows, resolve_path, text_lines, usage_error,
};
use super::fs_ops::fail_io;
use super::grep::grep_files;
use super::slice::select_lines;
use crate::args::Args;
use crate::builtin::{Flag, InputMode, Run, Signature, builtin};

static SIGNATURE: Signature = Signature {
    name: "cat",
    description: "Read file contents with Hashline anchors or raw bytes",
    flags: &[
        Flag::switch(
            'r',
            "raw",
            "write the bytes unchanged instead of Hashline rows",
        ),
        Flag::switch(
            'n',
            "number",
            "number the lines of raw output (Hashline rows always carry line numbers)",
        ),
        Flag::valued(
            'L',
            "lines",
            "emit only the lines in the 1-based inclusive range START:END of each file",
        ),
    ],
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    strict_options: true,
    ..Signature::BASE
};

builtin!(Cat, &SIGNATURE, run, reads_input = reads_input);

fn parse_line_range(spec: &str) -> Result<(u64, u64), StructuredDiagnostic> {
    let invalid = || {
        usage_error(
            format!("cat: invalid line range '{spec}'"),
            "cat [-r] [-n] [-L START:END] [FILE]...",
        )
    };
    let bound = |text: &str, open: u64| match text.trim() {
        "" => Ok(open),
        digits => digits.parse::<u64>().map_err(|_| invalid()),
    };
    let spec = spec.trim();
    let (start, end) = match spec
        .split_once(':')
        .or_else(|| spec.split_once(".."))
        .or_else(|| spec.split_once(','))
    {
        Some((start, end)) => (bound(start, 1)?, bound(end, u64::MAX)?),
        None if spec.is_empty() => return Err(invalid()),
        None => {
            let line = bound(spec, 0)?;
            (line, line)
        }
    };
    if start == 0 || start > end {
        return Err(invalid());
    }
    Ok((start, end))
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    read(session, args, None, input)
}

pub(crate) fn read(
    session: &mut Session,
    args: &[String],
    window: Option<Window>,
    input: Value,
) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let raw = args.has("raw");
    let number = args.has("number") && raw;
    let range = args.value("lines").map(parse_line_range).transpose()?;
    if args.operands.is_empty() && !number && range.is_none() {
        return Ok(input);
    }
    let operands: &[&str] = if args.operands.is_empty() {
        &["-"]
    } else {
        &args.operands
    };
    if let Some(window) = window {
        return Ok(windowed(session, operands, window));
    }
    let mut stdin = Some(input);
    let mut out = Vec::new();
    let mut sources: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut total = 0usize;
    for operand in operands {
        let (label, bytes) = if *operand == "-" {
            let bytes = stdin.take().map(Value::into_raw_bytes).unwrap_or_default();
            ("<stdin>", bytes)
        } else {
            let path = resolve_path(session, operand);
            match std::fs::read(&path) {
                Ok(bytes) => {
                    session.record_read(&path);
                    (*operand, bytes)
                }
                Err(e) => {
                    fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
                    continue;
                }
            }
        };
        total += bytes.len();
        sources.push((label, bytes));
    }
    let mut rows = hashline_rows(total / 16 + 16);
    let mut numbered = 0u64;
    for (label, bytes) in sources {
        let (start, end) = range.unwrap_or((1, u64::MAX));
        if !raw {
            let lines = text_lines(&bytes)
                .skip(start as usize - 1)
                .take((end - start).saturating_add(1) as usize);
            push_hashline_rows(&mut rows, label, start, lines);
        } else if number || range.is_some() {
            let lines = bytes.split_inclusive(|b| *b == b'\n').zip(1u64..);
            for (line, at) in lines
                .skip(start as usize - 1)
                .take_while(|(_, at)| *at <= end)
            {
                if number {
                    numbered += 1;
                    let shown = if range.is_some() { at } else { numbered };
                    out.extend_from_slice(format!("{shown:>6}\t").as_bytes());
                }
                out.extend_from_slice(line);
            }
        } else {
            out.extend_from_slice(&bytes);
        }
    }
    Ok(if raw {
        Value::from_bytes(out)
    } else {
        Value::from_batch(rows.finish())
    })
}

pub(crate) fn grepped(session: &mut Session, args: &[String], plan: &GrepPlan) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    grep_files(session, &args.operands, plan)
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}

enum Opened {
    Seekable(File, u64),
    Memory(Cursor<Vec<u8>>),
}

impl Opened {
    fn new(path: &Path) -> io::Result<Self> {
        let mut file = File::open(path)?;
        let meta = file.metadata()?;
        if meta.is_file() && meta.len() > 0 {
            return Ok(Self::Seekable(file, meta.len()));
        }
        let mut bytes = Vec::new();
        file.read_to_end(&mut bytes)?;
        Ok(Self::Memory(Cursor::new(bytes)))
    }

    fn with<T>(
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

struct Part<'a> {
    label: &'a str,
    first: u64,
    bytes: Vec<u8>,
}

fn row_count(bytes: &[u8]) -> u64 {
    text_lines(bytes).count() as u64
}

fn file_rows(s: &mut dyn ReadSeek, len: u64) -> io::Result<u64> {
    let mut last = [0u8];
    s.seek(SeekFrom::End(-1))?;
    s.read_exact(&mut last)?;
    Ok(count_newlines(s, len)? + u64::from(last[0] != b'\n'))
}

fn skipped_whole(s: &mut dyn ReadSeek, len: u64, skip: u64) -> io::Result<Option<u64>> {
    if skip == 0 {
        return Ok(None);
    }
    let rows = if len == 0 { 0 } else { file_rows(s, len)? };
    Ok((skip >= rows).then_some(rows))
}

fn windowed(session: &mut Session, operands: &[&str], window: Window) -> Value {
    let mut sources: Vec<(&str, Opened)> = Vec::new();
    for &operand in operands {
        let path = resolve_path(session, operand);
        match Opened::new(&path) {
            Ok(opened) => {
                session.record_read(&path);
                sources.push((operand, opened));
            }
            Err(e) => {
                fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
            }
        }
    }
    let mut parts: Vec<Part> = Vec::new();
    match window {
        Window::Last(n) => {
            let mut want = n;
            for (label, source) in sources.iter_mut().rev() {
                if want == 0 {
                    break;
                }
                let read = source.with(|s, len| {
                    let (start, bytes) = select_lines(s, len, Window::Last(want))?;
                    let first = if start == 0 {
                        1
                    } else {
                        count_newlines(s, start)? + 1
                    };
                    Ok((first, bytes))
                });
                match read {
                    Ok((first, bytes)) => {
                        want -= row_count(&bytes);
                        parts.push(Part {
                            label,
                            first,
                            bytes,
                        });
                    }
                    Err(e) => {
                        fail_io(session, Code::Cat, format!("cat: {label}"), &e);
                    }
                }
            }
            parts.reverse();
        }
        Window::First(n) => {
            let mut want = n;
            for (label, source) in &mut sources {
                if want == 0 {
                    break;
                }
                match source.with(|s, len| select_lines(s, len, Window::First(want))) {
                    Ok((_, bytes)) => {
                        want -= row_count(&bytes);
                        parts.push(Part {
                            label,
                            first: 1,
                            bytes,
                        });
                    }
                    Err(e) => {
                        fail_io(session, Code::Cat, format!("cat: {label}"), &e);
                    }
                }
            }
        }
        Window::From(n) => {
            let mut skip = n.saturating_sub(1);
            for (label, source) in &mut sources {
                let read = source.with(|s, len| match skipped_whole(s, len, skip)? {
                    Some(rows) => Ok((Some(rows), Vec::new())),
                    None => Ok((None, select_lines(s, len, Window::From(skip + 1))?.1)),
                });
                match read {
                    Ok((Some(rows), _)) => skip -= rows,
                    Ok((None, bytes)) => {
                        parts.push(Part {
                            label,
                            first: skip + 1,
                            bytes,
                        });
                        skip = 0;
                    }
                    Err(e) => {
                        fail_io(session, Code::Cat, format!("cat: {label}"), &e);
                    }
                }
            }
        }
    }
    let mut rows = hashline_rows(parts.iter().map(|p| p.bytes.len()).sum::<usize>() / 16 + 16);
    for part in &parts {
        push_hashline_rows(&mut rows, part.label, part.first, text_lines(&part.bytes));
    }
    Value::from_batch(rows.finish())
}
