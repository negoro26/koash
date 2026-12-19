use std::io::Write;
use std::ops::Range;

use nix::fcntl::OFlag;
use shell_core::Session;
use shell_core::value::{
    Code, Line, Record, Rows, StructuredDiagnostic, Value, hashline_tag, record,
};

use super::common::{resolve_path, what_if};
use crate::builtin;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

record! {
    struct PatchRow<'a> {
        file: &'a str,
        line: u64,
        new_hash: &'a str,
        old_hash: &'a str,
        status: &'a str,
    }
}

static SIGNATURE: Signature = Signature {
    name: "patch",
    description: "Apply hash-verified single-line or range edit using line:hash anchor",
    flags: &[
        Flag::long_switch(
            "delete",
            "remove the anchored line or range; written in place of the new text, which may itself start with a dash",
        ),
        Flag::long_switch("stdin", "read the replacement text from standard input"),
        Flag::long_switch(
            "what-if",
            "verify the anchors and preview the edit without writing",
        ),
    ],
    columns: <PatchRow<'static> as Record>::COLUMNS,
    input: InputMode::Lines,
    ..Signature::BASE
};

builtin!(Patch, &SIGNATURE, run, reads_input = reads_input);

fn reads_input(args: &[String]) -> bool {
    args.iter().any(|arg| arg == "--stdin")
}

fn anchor_error(message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::InvalidAnchor, message, None, None)
}

fn parse_anchor(raw: &str) -> Result<(usize, &str), StructuredDiagnostic> {
    let Some((line, hash)) = raw.split_once(':') else {
        return Err(anchor_error(format!(
            "invalid anchor `{raw}`, expected `line:hash`"
        )));
    };
    let line = line
        .parse::<usize>()
        .map_err(|_| anchor_error("line number must be positive integer"))?;
    if line == 0 {
        return Err(anchor_error("line numbers are 1-indexed"));
    }
    Ok((line, hash))
}

type Anchor<'a> = (usize, &'a str);

fn parse_range(raw: &str) -> Result<(Anchor<'_>, Anchor<'_>), StructuredDiagnostic> {
    let Some((start, end)) = raw.split_once("..") else {
        let anchor = parse_anchor(raw)?;
        return Ok((anchor, anchor));
    };
    let (start, end) = (parse_anchor(start)?, parse_anchor(end)?);
    if start.0 > end.0 {
        return Err(anchor_error(format!(
            "range start line {} exceeds end line {}",
            start.0, end.0
        )));
    }
    Ok((start, end))
}

fn replacement_lines(text: &str, from_stdin: bool) -> Vec<String> {
    let body = if from_stdin {
        if text.is_empty() {
            return Vec::new();
        }
        text.strip_suffix('\n').unwrap_or(text)
    } else {
        text
    };
    body.split('\n')
        .map(|line| line.strip_suffix('\r').unwrap_or(line).to_string())
        .collect()
}

#[derive(Default)]
struct Options<'a> {
    what_if: bool,
    delete: bool,
    stdin: bool,
    text: Option<&'a str>,
}

fn parse_options<'a>(
    args: impl Iterator<Item = &'a String>,
) -> Result<Options<'a>, StructuredDiagnostic> {
    let mut options = Options::default();
    for arg in args {
        match arg.as_str() {
            "--what-if" if options.text.is_none() => options.what_if = true,
            "--delete" if options.text.is_none() && !options.stdin => options.delete = true,
            "--stdin" if options.text.is_none() && !options.delete => options.stdin = true,
            _ if options.text.is_none() => options.text = Some(arg),
            _ => {
                return Err(StructuredDiagnostic::new(
                    Code::Args,
                    format!("patch: unexpected extra argument `{arg}`"),
                    None,
                    None,
                ));
            }
        }
    }
    Ok(options)
}

fn line_tag(raw: &[u8]) -> String {
    String::from_utf8_lossy(&Line::new(raw).tag()).into_owned()
}

fn spliced(raws: &[&[u8]], replaced: Range<usize>, new_lines: &[String]) -> Vec<u8> {
    let ending = |at: usize| Line::new(raws[at]).terminator();
    let fallback = raws
        .iter()
        .map(|raw| Line::new(raw).terminator())
        .find(|ending| !ending.is_empty())
        .unwrap_or(b"\n");
    let size = raws.iter().map(|raw| raw.len()).sum::<usize>();
    let mut out = Vec::with_capacity(size);
    for raw in &raws[..replaced.start] {
        out.extend_from_slice(raw);
    }
    let last = replaced.end - 1;
    for (at, text) in new_lines.iter().enumerate() {
        out.extend_from_slice(text.as_bytes());
        let paired = ending((replaced.start + at).min(last));
        let kept = if at + 1 == new_lines.len() {
            ending(last)
        } else if paired.is_empty() {
            fallback
        } else {
            paired
        };
        out.extend_from_slice(kept);
    }
    for raw in &raws[replaced.end..] {
        out.extend_from_slice(raw);
    }
    out
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let leading = args
        .iter()
        .take_while(|arg| matches!(arg.as_str(), "--what-if" | "--stdin"))
        .count();
    let (flags, rest) = args.split_at(leading);
    let [file_arg, anchor, tail @ ..] = rest else {
        return Err(StructuredDiagnostic::new(
            Code::Args,
            "patch requires [--what-if] [--stdin] <file> <line:hash[..line:hash]> [<new_text> | --delete | --stdin]",
            None,
            Some("example: patch src/main.rs 42:a9f \"let x = 1;\"".to_string()),
        ));
    };
    let options = parse_options(flags.iter().chain(tail))?;
    let ((start, start_hash), (end, end_hash)) = parse_range(anchor)?;
    let new_lines = if options.delete {
        Vec::new()
    } else if options.stdin {
        let text = String::from_utf8(input.into_text_bytes()).map_err(|e| {
            StructuredDiagnostic::new(
                Code::PatchRead,
                format!("invalid UTF-8 stdin: {e}"),
                None,
                None,
            )
        })?;
        replacement_lines(&text, true)
    } else if let Some(text) = options.text {
        replacement_lines(text, false)
    } else {
        return Err(StructuredDiagnostic::new(
            Code::Args,
            "patch requires replacement text, --stdin, or --delete",
            None,
            None,
        ));
    };

    let path = resolve_path(session, file_arg);
    let content = std::fs::read(&path)
        .map_err(|e| StructuredDiagnostic::from_io(Code::PatchRead, &e, None))?;
    session.record_read(&path);
    let raws: Vec<&[u8]> = content.split_inclusive(|b| *b == b'\n').collect();
    for (line, expected) in [(start, start_hash), (end, end_hash)] {
        let Some(raw) = raws.get(line - 1) else {
            return Err(StructuredDiagnostic::new(
                Code::HashMismatch,
                format!("line {line} out of bounds (file has {} lines)", raws.len()),
                None,
                Some("re-read the file with `cat` or `grep` to get fresh anchors".to_string()),
            ));
        };
        let actual = line_tag(raw);
        if !actual.eq_ignore_ascii_case(expected) {
            return Err(StructuredDiagnostic::new(
                Code::HashMismatch,
                format!(
                    "hash mismatch at {file_arg}:{line}: expected `{expected}`, found `{actual}`"
                ),
                None,
                Some("file changed since last read; re-read with `cat` or `grep`".to_string()),
            ));
        }
    }
    let old_hash = line_tag(raws[start - 1]);
    let new_hash = new_lines
        .first()
        .map(|line| hashline_tag(line))
        .unwrap_or_default();

    if options.what_if {
        let detail = match (options.delete, start == end, new_lines.len()) {
            (true, true, _) => format!("delete line {start} ({old_hash})"),
            (true, false, _) => format!("delete lines {start}..{end}"),
            (false, true, 1) => format!("line {start}: {old_hash} -> {new_hash}"),
            _ => format!("lines {start}..{end} -> {} lines", new_lines.len()),
        };
        return Ok(what_if([("patch", file_arg.as_str(), detail)]));
    }

    let place = session.gate()?.at(&path)?;
    let updated = spliced(&raws, start - 1..end, &new_lines);
    session.record_preimage(&path);
    let mode = session.creation_mode(0o666);
    place
        .open(OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC, mode)
        .and_then(|mut file| file.write_all(&updated))
        .map_err(|e| StructuredDiagnostic::from_io(Code::PatchWrite, &e, None))?;
    session.record_mutation(path.to_string_lossy().to_string());
    let mut rows = Rows::of::<PatchRow>(1);
    rows.push(&PatchRow {
        file: file_arg,
        line: start as u64,
        new_hash: &new_hash,
        old_hash: &old_hash,
        status: if options.delete { "deleted" } else { "patched" },
    });
    Ok(Value::from_batch(rows.finish()))
}
