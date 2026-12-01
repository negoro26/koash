use serde_json::{Value as JsonVal, json};
use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, StructuredRecord, Value, hashline_tag};

use super::common::{WhatIfRow, WhatIfRows, resolve_path};
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Patch;

static SIGNATURE: Signature = Signature {
    name: "patch",
    aliases: &[],
    description: "Apply hash-verified single-line or range edit using line:hash anchor",
    flags: &[
        Flag::long_switch(
            "delete",
            "remove the anchored line or range; written in place of new text",
        ),
        Flag::long_switch("stdin", "read replacement text from standard input"),
        Flag::long_switch("what-if", "verify anchor and preview edit without writing"),
    ],
    columns: crate::builtin::columns!["file", "line", "old_hash", "new_hash", "status"],
    input: InputMode::Lines,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
};

fn parse_single_anchor(raw: &str) -> Result<(usize, &str), StructuredDiagnostic> {
    let Some((line_str, expected_hash)) = raw.split_once(':') else {
        return Err(StructuredDiagnostic::new(
            "E_INVALID_ANCHOR",
            format!("invalid anchor `{raw}`, expected `line:hash`"),
            None,
            None,
        ));
    };
    let line_num = line_str.parse::<usize>().map_err(|_| {
        StructuredDiagnostic::new(
            "E_INVALID_ANCHOR",
            "line number must be positive integer",
            None,
            None,
        )
    })?;
    if line_num == 0 {
        return Err(StructuredDiagnostic::new(
            "E_INVALID_ANCHOR",
            "line numbers are 1-indexed",
            None,
            None,
        ));
    }
    Ok((line_num, expected_hash))
}

fn parse_anchor_range(raw: &str) -> Result<(usize, &str, usize, &str), StructuredDiagnostic> {
    if let Some((start_s, end_s)) = raw.split_once("..") {
        let (s_line, s_hash) = parse_single_anchor(start_s)?;
        let (e_line, e_hash) = parse_single_anchor(end_s)?;
        if s_line > e_line {
            return Err(StructuredDiagnostic::new(
                "E_INVALID_ANCHOR",
                format!("range start line {s_line} exceeds end line {e_line}"),
                None,
                None,
            ));
        }
        Ok((s_line, s_hash, e_line, e_hash))
    } else {
        let (line, hash) = parse_single_anchor(raw)?;
        Ok((line, hash, line, hash))
    }
}

fn split_replacement_lines(raw: &str, from_stdin: bool) -> Vec<String> {
    if from_stdin && raw.is_empty() {
        return Vec::new();
    }
    let body = if from_stdin {
        raw.strip_suffix('\n').unwrap_or(raw)
    } else {
        raw
    };
    body.split('\n')
        .map(|l| l.strip_suffix('\r').unwrap_or(l).to_string())
        .collect()
}

impl Builtin for Patch {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn reads_input(&self, args: &[String]) -> bool {
        args.iter().any(|a| a == "--stdin")
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let mut what_if = false;
        let mut from_stdin = false;
        let mut rest: &[String] = args;
        loop {
            match rest.first().map(String::as_str) {
                Some("--what-if") => {
                    what_if = true;
                    rest = &rest[1..];
                }
                Some("--stdin") => {
                    from_stdin = true;
                    rest = &rest[1..];
                }
                _ => break,
            }
        }
        if rest.len() < 2 {
            return Err(StructuredDiagnostic::new(
                "E_ARGS",
                "patch requires [--what-if] [--stdin] <file> <line:hash[..end:hash]> [<new_text> | --delete | --stdin]",
                None,
                Some("example: patch src/main.rs 42:a9f \"let x = 1;\"".to_string()),
            ));
        }

        let file_arg = &rest[0];
        let anchor = &rest[1];
        let (start_line, start_hash, end_line, end_hash) = parse_anchor_range(anchor)?;

        let mut is_delete = false;
        let mut inline_text: Option<&String> = None;
        for arg in &rest[2..] {
            match arg.as_str() {
                "--delete" if inline_text.is_none() && !from_stdin => is_delete = true,
                "--stdin" if inline_text.is_none() && !is_delete => from_stdin = true,
                "--what-if" if inline_text.is_none() => what_if = true,
                _ if inline_text.is_none() => inline_text = Some(arg),
                _ => {
                    return Err(StructuredDiagnostic::new(
                        "E_ARGS",
                        format!("patch: unexpected extra argument `{arg}`"),
                        None,
                        None,
                    ));
                }
            }
        }

        let replacement_lines: Vec<String> = if is_delete {
            Vec::new()
        } else if from_stdin {
            let bytes = input.into_raw_bytes();
            let text = String::from_utf8(bytes).map_err(|e| {
                StructuredDiagnostic::new(
                    "E_PATCH_READ",
                    format!("invalid UTF-8 stdin: {e}"),
                    None,
                    None,
                )
            })?;
            split_replacement_lines(&text, true)
        } else if let Some(t) = inline_text {
            split_replacement_lines(t, false)
        } else {
            return Err(StructuredDiagnostic::new(
                "E_ARGS",
                "patch requires replacement text, --stdin, or --delete",
                None,
                None,
            ));
        };

        let path = resolve_path(session, file_arg);
        let content = std::fs::read_to_string(&path)
            .map_err(|e| StructuredDiagnostic::from_io("E_PATCH_READ", &e, None))?;
        session.record_read(&path);
        let mut lines: Vec<String> = content.lines().map(|l| l.to_string()).collect();

        for (ln, expected) in [(start_line, start_hash), (end_line, end_hash)] {
            if ln > lines.len() {
                return Err(StructuredDiagnostic::new(
                    "E_HASH_MISMATCH",
                    format!("line {ln} out of bounds (file has {} lines)", lines.len()),
                    None,
                    Some("re-read the file with `cat` or `grep` to get fresh anchors".to_string()),
                ));
            }
            let actual = hashline_tag(&lines[ln - 1]);
            if actual != expected {
                return Err(StructuredDiagnostic::new(
                    "E_HASH_MISMATCH",
                    format!(
                        "hash mismatch at {file_arg}:{ln}: expected `{expected}`, found `{actual}`"
                    ),
                    None,
                    Some("file changed since last read; re-read with `cat` or `grep`".to_string()),
                ));
            }
        }

        let actual_start_hash = hashline_tag(&lines[start_line - 1]);
        let new_hash = replacement_lines
            .first()
            .map(|l| hashline_tag(l))
            .unwrap_or_default();

        if what_if {
            let detail = if is_delete {
                if start_line == end_line {
                    format!("delete line {start_line} ({actual_start_hash})")
                } else {
                    format!("delete lines {start_line}..{end_line}")
                }
            } else if start_line == end_line && replacement_lines.len() == 1 {
                format!("line {start_line}: {actual_start_hash} -> {new_hash}")
            } else {
                format!(
                    "lines {start_line}..{end_line} -> {} lines",
                    replacement_lines.len()
                )
            };
            let mut rows = WhatIfRows::new();
            rows.push(&WhatIfRow {
                action: "patch",
                path: file_arg,
                detail: &detail,
            });
            return Ok(Value::from_batch(rows.finish_or_empty()?));
        }

        session.check_write_allowed(&path)?;
        if is_delete {
            lines.drain(start_line - 1..end_line);
        } else {
            lines.splice(start_line - 1..end_line, replacement_lines);
        }

        let mut updated = lines.join("\n");
        if content.ends_with('\n') && !updated.is_empty() {
            updated.push('\n');
        }
        session.record_preimage(&path);
        std::fs::write(&path, updated)
            .map_err(|e| StructuredDiagnostic::from_io("E_PATCH_WRITE", &e, None))?;
        session.record_mutation(path.to_string_lossy().to_string());

        let mut rec = StructuredRecord::new();
        rec.insert("file".to_string(), JsonVal::String(file_arg.clone()));
        rec.insert("line".to_string(), json!(start_line));
        rec.insert("old_hash".to_string(), JsonVal::String(actual_start_hash));
        rec.insert("new_hash".to_string(), JsonVal::String(new_hash));
        rec.insert(
            "status".to_string(),
            JsonVal::String(if is_delete { "deleted" } else { "patched" }.to_string()),
        );
        Value::from_records(vec![rec])
    }
}
