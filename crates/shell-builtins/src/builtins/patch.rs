use std::io::{Seek, SeekFrom, Write};
use std::ops::Range;
use std::os::unix::fs::MetadataExt;

use nix::fcntl::OFlag;
use shell_core::Session;
use shell_core::value::{
    Code, Line, Record, Rows, StructuredDiagnostic, Value, hashline_tag, record,
};

use super::common::{read_operand, usage_error, what_if};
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

fn check_flag(arg: &str) -> Result<(), StructuredDiagnostic> {
    let Some(rest) = arg.strip_prefix("--").filter(|s| !s.is_empty()) else {
        return Ok(());
    };
    let name = rest.split_once('=').map_or(rest, |(n, _)| n);
    if !SIGNATURE.flags.iter().any(|f| f.long == name) {
        return Err(usage_error(
            format!("patch: unknown option `{arg}`"),
            "patch [--what-if] [--stdin] <file> <line:hash[..line:hash]> [<new_text> | --delete | --stdin]",
        ));
    }
    Ok(())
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
            _ if options.text.is_none() && !options.delete && !options.stdin => {
                options.text = Some(arg);
            }
            _ => {
                check_flag(arg)?;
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

struct Located {
    start: Range<usize>,
    end: Range<usize>,
    fallback: &'static [u8],
}

fn locate_lines(content: &[u8], start: usize, end: usize) -> Result<Located, (usize, usize)> {
    let mut line_no = 1usize;
    let mut line_start = 0usize;
    let mut start_range = None;
    let mut end_range = None;
    let mut fallback = b"\n" as &'static [u8];
    for nl in memchr::memchr_iter(b'\n', content) {
        let range = line_start..nl + 1;
        if line_no == 1 {
            fallback = Line::new(&content[range.clone()]).terminator();
        }
        if line_no == start {
            start_range = Some(range.clone());
        }
        if line_no == end {
            end_range = Some(range);
            break;
        }
        line_start = nl + 1;
        line_no += 1;
    }
    let total = if line_start < content.len() {
        let range = line_start..content.len();
        if line_no == start && start_range.is_none() {
            start_range = Some(range.clone());
        }
        if line_no == end && end_range.is_none() {
            end_range = Some(range);
        }
        line_no
    } else {
        line_no - 1
    };
    let Some(start_range) = start_range else {
        return Err((start, total));
    };
    let Some(end_range) = end_range else {
        return Err((end, total));
    };
    Ok(Located {
        start: start_range,
        end: end_range,
        fallback,
    })
}

fn replacement_bytes(content: &[u8], located: &Located, new_lines: &[String]) -> Vec<u8> {
    if new_lines.is_empty() {
        return Vec::new();
    }
    let slice = &content[located.start.start..located.end.end];
    let endings: Vec<&'static [u8]> = slice
        .split_inclusive(|b| *b == b'\n')
        .map(|raw| Line::new(raw).terminator())
        .collect();
    let last = endings.len().saturating_sub(1);
    let cap = new_lines.iter().map(|s| s.len() + 2).sum();
    let mut out = Vec::with_capacity(cap);
    for (at, text) in new_lines.iter().enumerate() {
        out.extend_from_slice(text.as_bytes());
        let paired = endings[at.min(last)];
        let kept = if at + 1 == new_lines.len() {
            endings[last]
        } else if paired.is_empty() {
            located.fallback
        } else {
            paired
        };
        out.extend_from_slice(kept);
    }
    out
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let leading = args
        .iter()
        .take_while(|arg| matches!(arg.as_str(), "--what-if" | "--stdin"))
        .count();
    let (flags, rest) = args.split_at(leading);
    if let Some(first) = rest.first() {
        check_flag(first)?;
    }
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

    let (path, content) = read_operand(session, file_arg, false)
        .map_err(|e| StructuredDiagnostic::from_io(Code::PatchRead, &e, None))?;
    let located = locate_lines(&content, start, end).map_err(|(line, total)| {
        StructuredDiagnostic::new(
            Code::HashMismatch,
            format!("line {line} out of bounds (file has {total} lines)"),
            None,
            Some("re-read the file with `cat` or `grep` to get fresh anchors".to_string()),
        )
    })?;
    for (line, expected, range) in [
        (start, start_hash, &located.start),
        (end, end_hash, &located.end),
    ] {
        let actual = line_tag(&content[range.clone()]);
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
    let old_hash = line_tag(&content[located.start.clone()]);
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
    let replacement = replacement_bytes(&content, &located, &new_lines);
    let start_off = located.start.start;
    let tail = &content[located.end.end..];
    let new_len = (start_off + replacement.len() + tail.len()) as u64;
    session.record_preimage(&path);
    let mode = session.creation_mode(0o666);
    let mut file = place
        .open(OFlag::O_RDWR | OFlag::O_CREAT, mode)
        .map_err(|e| StructuredDiagnostic::from_io(Code::PatchWrite, &e, None))?;
    file.seek(SeekFrom::Start(start_off as u64))
        .and_then(|_| file.write_all(&replacement))
        .and_then(|_| file.write_all(tail))
        .and_then(|_| file.set_len(new_len))
        .map_err(|e| StructuredDiagnostic::from_io(Code::PatchWrite, &e, None))?;
    if let Ok(meta) = file.metadata() {
        let hash = Session::hash_postimage_slices(&[&content[..start_off], &replacement, tail]);
        session.record_postimage_hash(&path, new_len, meta.mode() & 0o7777, hash);
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    fn argv(words: &[&str]) -> Vec<String> {
        words.iter().map(|s| (*s).to_string()).collect()
    }

    #[test]
    fn unknown_long_flags_return_args_error_naming_the_flag() {
        let mut session = Session::new(false).unwrap();
        for case in [
            &["--bogus", "f.txt", "1:abc"][..],
            &["--bogus", "f.txt", "1:abc", "new"],
            &["--what-if", "--bogus", "f.txt", "1:abc", "new"],
            &["f.txt", "1:abc", "--delete", "--bogus"],
            &["f.txt", "1:abc", "new", "--bogus"],
            &["f.txt", "1:abc", "--stdin", "--bogus"],
            &["--bogus=1", "f.txt", "1:abc", "new"],
        ] {
            let Err(err) = run(&mut session, &argv(case), Value::Empty) else {
                panic!("{case:?}: expected error");
            };
            assert_eq!(err.code, Code::Args, "{case:?}: {err}");
            assert!(
                err.to_string().contains("--bogus"),
                "{case:?}: expected --bogus in {err}"
            );
        }
    }

    #[test]
    fn dash_prefixed_replacement_text_is_preserved() {
        let args = argv(&["-x"]);
        let opts = parse_options(args.iter()).unwrap();
        assert_eq!(opts.text, Some("-x"));
        assert!(!opts.delete && !opts.stdin && !opts.what_if);
    }
}
