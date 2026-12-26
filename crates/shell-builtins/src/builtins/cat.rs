use std::fs::File;
use std::io::{self, Read, SeekFrom, Write};
use std::os::fd::AsRawFd;

use shell_core::exec::{StreamOut, open_stdin_reader};
use shell_core::value::{
    Code, StructuredDiagnostic, Value, hashline_bytes, hashline_bytes_x4, write_json_str,
    write_u64_ascii,
};
use shell_core::{Endpoint, Session};

use super::common::{
    GrepPlan, HASHLINE_COLUMNS, Opened, OperandRead, ReadSeek, Window, count_newlines,
    hashline_rows, open_guarded_operand, operands_read_stdin, push_hashline_rows, raw_lines,
    read_operand, resolve_path, usage_error,
};
use super::fs_ops::{fail, fail_io};
use super::grep::grep_files;
use super::slice::select_lines;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

const MIN_STREAMED_BYTES: u64 = 1 << 20;
const MAX_OPEN_FILES: usize = 64;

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
    text_tool: true,
    ..Signature::BASE
};

builtin!(
    Cat,
    &SIGNATURE,
    run,
    reads_input = reads_input,
    streams_stdin = streams_stdin,
    system_text = system_text,
    relays_stdin = relays_stdin,
    raw_option = raw_option,
    output_files = output_files
);

fn relays_stdin(args: &[String]) -> bool {
    args.is_empty()
}

fn raw_option(session: &Session, args: &[String]) -> Option<&'static str> {
    let parsed = Args::parse(&SIGNATURE, args).ok()?;
    let special = |operand: &str| {
        operand != "-"
            && std::fs::metadata(session.resolve_path(operand))
                .is_ok_and(|meta| !meta.is_file() && !meta.is_dir())
    };
    (!parsed.has("raw") && parsed.operands.iter().any(|o| special(o))).then_some("--raw")
}

fn system_text(args: &[String]) -> bool {
    Args::parse(&SIGNATURE, args)
        .is_ok_and(|args| args.has("number") && !args.has("raw") && args.value("lines").is_none())
}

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

fn copy_reader(
    mut reader: impl Read,
    at_once: bool,
    out: &mut StreamOut,
    buf: &mut [u8],
) -> io::Result<bool> {
    loop {
        match reader.read(buf) {
            Ok(0) => return Ok(true),
            Ok(n) => {
                if out.write_bytes(&buf[..n]).is_err() || at_once && out.flush_buf().is_err() {
                    return Ok(false);
                }
            }
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
}

fn fail_own_output(session: &mut Session, operand: &str) {
    let message = format!("cat: {operand}: input file is output file");
    fail(session, Code::Cat, message);
}

fn stream_raw_operands(
    session: &mut Session,
    operands: &[&str],
    mut stdin: Option<Value>,
    mut out: StreamOut,
) -> Value {
    let mut buf = vec![0u8; 128 * 1024];
    for operand in operands {
        if *operand == "-" {
            match stdin.take() {
                Some(Value::Empty)
                    if session
                        .fds
                        .get(0)
                        .and_then(Endpoint::raw)
                        .is_some_and(|input| out.feeds_on(input)) =>
                {
                    fail_own_output(session, operand);
                }
                Some(Value::Empty) => match open_stdin_reader(&session.fds) {
                    Ok(Some((reader, regular))) => {
                        match copy_reader(reader, !regular, &mut out, &mut buf) {
                            Ok(true) => {}
                            Ok(false) => break,
                            Err(e) => {
                                fail_io(session, Code::Cat, "cat: -".to_string(), &e);
                            }
                        }
                    }
                    Ok(None) => {}
                    Err(e) => {
                        fail_io(session, Code::Cat, "cat: -".to_string(), &e);
                    }
                },
                Some(value) => {
                    let bytes = value.into_text_bytes();
                    if out.write_bytes(&bytes).is_err() {
                        break;
                    }
                }
                None => {}
            }
            continue;
        }
        match open_guarded_operand(session, operand) {
            Ok(OperandRead::Bytes(bytes)) => {
                if out.write_bytes(&bytes).is_err() {
                    break;
                }
            }
            Ok(OperandRead::File(file)) if out.feeds_on(file.as_raw_fd()) => {
                fail_own_output(session, operand);
            }
            Ok(OperandRead::File(file)) => match copy_reader(file, false, &mut out, &mut buf) {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => {
                    fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
                }
            },
            Err(e) => {
                fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
            }
        }
    }
    let _ = out.finish();
    Value::Empty
}

fn strip_ending(raw: &[u8]) -> &[u8] {
    let body = raw.strip_suffix(b"\n").unwrap_or(raw);
    body.strip_suffix(b"\r").unwrap_or(body)
}

fn write_json_line(
    out: &mut Vec<u8>,
    first: &mut bool,
    file_prefix: &[u8],
    line_no: u64,
    tag: [u8; 3],
    body: &[u8],
    valid_utf8: bool,
) {
    if *first {
        out.extend_from_slice(b"[\n  {\n");
        *first = false;
    } else {
        out.extend_from_slice(b",\n  {\n");
    }
    out.extend_from_slice(file_prefix);
    out.extend_from_slice(&tag);
    out.extend_from_slice(b"\",\n    \"line\": ");
    let _ = write_u64_ascii(out, line_no);
    out.extend_from_slice(b",\n    \"text\": ");
    if valid_utf8 && let Ok(text) = std::str::from_utf8(body) {
        let _ = write_json_str(out, text);
    } else {
        let text = String::from_utf8_lossy(body);
        let _ = write_json_str(out, &text);
    }
    out.extend_from_slice(b"\n  }");
}

fn append_json_chunk(
    chunk: &[u8],
    file_prefix: &[u8],
    line_no: &mut u64,
    first: &mut bool,
    out: &mut Vec<u8>,
) {
    let valid_utf8 = std::str::from_utf8(chunk).is_ok();
    let mut batch: [&[u8]; 4] = [&[]; 4];
    let mut batch_len = 0usize;
    let mut pos = 0usize;
    for nl in memchr::memchr_iter(b'\n', chunk) {
        batch[batch_len] = strip_ending(&chunk[pos..=nl]);
        batch_len += 1;
        pos = nl + 1;
        if batch_len == 4 {
            let tags = hashline_bytes_x4(batch);
            for i in 0..4 {
                *line_no += 1;
                write_json_line(
                    out,
                    first,
                    file_prefix,
                    *line_no,
                    tags[i],
                    batch[i],
                    valid_utf8,
                );
            }
            batch_len = 0;
        }
    }
    if pos < chunk.len() {
        batch[batch_len] = strip_ending(&chunk[pos..]);
        batch_len += 1;
    }
    for body in &batch[..batch_len] {
        *line_no += 1;
        let tag = hashline_bytes(body);
        write_json_line(out, first, file_prefix, *line_no, tag, body, valid_utf8);
    }
}

pub(crate) fn to_json(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let mut stream = StreamOut::open(&session.fds);
    let mut out = if stream.is_some() {
        Vec::with_capacity(256 * 1024)
    } else {
        let est: usize = args
            .operands
            .iter()
            .filter_map(|op| std::fs::metadata(resolve_path(session, op)).ok())
            .map(|m| m.len() as usize)
            .sum();
        Vec::with_capacity(est.saturating_mul(5) / 2 + 64)
    };
    let mut first = true;
    let mut read_buf = vec![0u8; 256 * 1024];
    for operand in &args.operands {
        let mut file_prefix = Vec::with_capacity(operand.len() + 36);
        file_prefix.extend_from_slice(b"    \"file\": ");
        let _ = write_json_str(&mut file_prefix, operand);
        file_prefix.extend_from_slice(b",\n    \"hash\": \"");
        let mut line_no = 0u64;
        match open_guarded_operand(session, operand) {
            Ok(OperandRead::Bytes(bytes)) => {
                append_json_chunk(&bytes, &file_prefix, &mut line_no, &mut first, &mut out);
                if let Some(s) = stream.as_mut()
                    && !out.is_empty()
                {
                    let _ = s.write_bytes(&out);
                    out.clear();
                }
            }
            Ok(OperandRead::File(mut file)) => {
                let mut filled = 0usize;
                loop {
                    let read = match file.read(&mut read_buf[filled..]) {
                        Ok(n) => n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
                        Err(e) => {
                            fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
                            break;
                        }
                    };
                    let eof = read == 0;
                    filled += read;
                    let end = if eof {
                        filled
                    } else if let Some(at) = memchr::memrchr(b'\n', &read_buf[..filled]) {
                        at + 1
                    } else {
                        read_buf.resize(read_buf.len() * 2, 0);
                        continue;
                    };
                    if end > 0 {
                        append_json_chunk(
                            &read_buf[..end],
                            &file_prefix,
                            &mut line_no,
                            &mut first,
                            &mut out,
                        );
                        if let Some(s) = stream.as_mut()
                            && out.len() >= 128 * 1024
                        {
                            let failed = s.write_bytes(&out).is_err();
                            out.clear();
                            if failed {
                                break;
                            }
                        }
                    }
                    if eof {
                        break;
                    }
                    read_buf.copy_within(end..filled, 0);
                    filled -= end;
                }
            }
            Err(e) => {
                fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
            }
        }
    }
    if first {
        out.extend_from_slice(b"[]\n");
    } else {
        out.extend_from_slice(b"\n]\n");
    }
    if let Some(mut s) = stream {
        let _ = s.write_bytes(&out);
        let _ = s.finish();
        return Ok(Value::Empty);
    }
    Ok(Value::from_bytes(out))
}

pub(crate) fn read(
    session: &mut Session,
    args: &[String],
    window: Option<Window>,
    input: Value,
) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let number = args.has("number") && args.has("raw");
    let raw = args.has("raw") || (session.fds.wants_text() && !args.has("number"));
    let range = args.value("lines").map(parse_line_range).transpose()?;
    if args.operands.is_empty() && !number && range.is_none() {
        if matches!(input, Value::Empty) {
            if raw && let Some(out) = StreamOut::open(&session.fds) {
                return Ok(stream_raw_operands(session, &["-"], Some(input), out));
            }
            if let Ok(Some((mut reader, _))) = open_stdin_reader(&session.fds) {
                let mut buf = Vec::new();
                if let Err(e) = reader.read_to_end(&mut buf) {
                    fail_io(session, Code::Cat, "cat: -".to_string(), &e);
                }
                return Ok(Value::from_bytes(buf));
            }
        }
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
    if raw
        && !number
        && range.is_none()
        && let Some(out) = StreamOut::open(&session.fds)
    {
        return Ok(stream_raw_operands(session, operands, Some(input), out));
    }
    let mut stdin = Some(input);
    let mut out = Vec::new();
    let mut sources: Vec<(&str, Vec<u8>)> = Vec::new();
    let mut total = 0usize;
    for operand in operands {
        let (label, bytes) = if *operand == "-" {
            let bytes = match stdin.take() {
                Some(Value::Empty) => {
                    let mut buf = Vec::new();
                    if let Ok(Some((mut reader, _))) = open_stdin_reader(&session.fds)
                        && let Err(e) = reader.read_to_end(&mut buf)
                    {
                        fail_io(session, Code::Cat, "cat: -".to_string(), &e);
                    }
                    buf
                }
                Some(value) => value.into_text_bytes(),
                None => Vec::new(),
            };
            ("<stdin>", bytes)
        } else {
            match read_operand(session, operand, true) {
                Ok((_, bytes)) => (*operand, bytes),
                Err(e) => {
                    fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
                    continue;
                }
            }
        };
        total += bytes.len();
        sources.push((label, bytes));
    }
    if raw {
        let mut numbered = 0u64;
        for (_, bytes) in sources {
            let (start, end) = range.unwrap_or((1, u64::MAX));
            if number || range.is_some() {
                let lines = bytes.split_inclusive(|b| *b == b'\n').zip(1u64..);
                for (line, at) in lines
                    .skip(start as usize - 1)
                    .take_while(|(_, at)| *at <= end)
                {
                    if number {
                        numbered += 1;
                        let shown = if range.is_some() { at } else { numbered };
                        let _ = write!(&mut out, "{shown:>6}\t");
                    }
                    out.extend_from_slice(line);
                }
            } else if out.is_empty() {
                out = bytes;
            } else {
                out.extend_from_slice(&bytes);
            }
        }
        return Ok(Value::from_bytes(out));
    }
    let mut rows = hashline_rows(total / 16 + 16);
    for (label, bytes) in sources {
        let (start, end) = range.unwrap_or((1, u64::MAX));
        let lines = raw_lines(&bytes)
            .skip(start as usize - 1)
            .take((end - start).saturating_add(1) as usize);
        push_hashline_rows(&mut rows, label, start, lines);
    }
    Ok(Value::from_batch(rows.finish()))
}

pub(crate) fn grepped(session: &mut Session, args: &[String], plan: &GrepPlan) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    grep_files(session, &args.operands, plan)
}

fn reads_input(args: &[String]) -> bool {
    operands_read_stdin(&SIGNATURE, args)
}

fn streams_stdin(args: &[String], wants_text: bool) -> bool {
    let Ok(parsed) = Args::parse(&SIGNATURE, args) else {
        return false;
    };
    let raw = parsed.has("raw") || (wants_text && !parsed.has("number"));
    raw && !parsed.has("number") && parsed.value("lines").is_none()
}

fn output_files(session: &mut Session, args: &[String], wants_text: bool) -> Option<Vec<File>> {
    if !streams_stdin(args, wants_text) || reads_input(args) {
        return None;
    }
    let parsed = Args::parse(&SIGNATURE, args).ok()?;
    if parsed.operands.len() > MAX_OPEN_FILES {
        return None;
    }
    let mut total = 0;
    for operand in &parsed.operands {
        let meta = std::fs::metadata(resolve_path(session, operand)).ok()?;
        if !meta.is_file() {
            return None;
        }
        total += meta.len();
    }
    if total < MIN_STREAMED_BYTES {
        return None;
    }
    parsed
        .operands
        .iter()
        .map(|operand| match open_guarded_operand(session, operand) {
            Ok(OperandRead::File(file)) => Some(file),
            Ok(OperandRead::Bytes(_)) | Err(_) => None,
        })
        .collect()
}

struct Part<'a> {
    label: &'a str,
    first: u64,
    bytes: Vec<u8>,
}

fn row_count(bytes: &[u8]) -> u64 {
    raw_lines(bytes).count() as u64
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
        let opened = open_guarded_operand(session, operand).and_then(|read| match read {
            OperandRead::Bytes(bytes) => Ok(Opened::from_bytes(bytes)),
            OperandRead::File(file) => Opened::from_file(file),
        });
        match opened {
            Ok(opened) => sources.push((operand, opened)),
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
        push_hashline_rows(&mut rows, part.label, part.first, raw_lines(&part.bytes));
    }
    Value::from_batch(rows.finish())
}
