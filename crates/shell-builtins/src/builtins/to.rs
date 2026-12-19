use shell_core::Session;
use shell_core::exec::StreamOut;
use shell_core::value::{Code, RecordBatch, StructuredDiagnostic, Value, batch_to_compact_sigil};

use crate::builtin;
use shell_core::exec::builtin::{InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "to",
    description: "Serialize structured records (to json, compact, csv, tsv, md)",
    input: InputMode::Table,
    ..Signature::BASE
};

builtin!(ToFormat, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let fmt = args.first().map(|s| s.as_str()).unwrap_or("json");
    let batch = input.into_batch();
    match fmt {
        "json" => {
            if let Some(mut stream) = StreamOut::open(&session.fds) {
                let _ = batch.write_pretty_json(&mut stream);
                let _ = stream.finish();
                return Ok(Value::Empty);
            }
            let mut out = Vec::with_capacity(batch.nrows().saturating_mul(64).max(4));
            batch
                .write_pretty_json(&mut out)
                .map_err(|e| StructuredDiagnostic::new(Code::Json, e.to_string(), None, None))?;
            Ok(Value::from_bytes(out))
        }
        "compact" => {
            let sigil = batch_to_compact_sigil(&batch);
            Ok(Value::from_bytes(sigil.into_bytes()))
        }
        "csv" => Ok(Value::from_bytes(
            format_delimited(&batch, ',').into_bytes(),
        )),
        "tsv" => Ok(Value::from_bytes(
            format_delimited(&batch, '\t').into_bytes(),
        )),
        "md" => Ok(Value::from_bytes(format_markdown(&batch).into_bytes())),
        other => Err(StructuredDiagnostic::new(
            Code::Args,
            format!("unsupported `to` format `{other}`"),
            None,
            Some("formats: json, compact, csv, tsv, md".to_string()),
        )),
    }
}

fn format_delimited(batch: &RecordBatch, delim: char) -> String {
    if batch.ncols() == 0 {
        return String::new();
    }
    let quote_empty = batch.ncols() == 1;
    let mut out = String::new();
    for (i, name) in batch.schema().names().enumerate() {
        if i > 0 {
            out.push(delim);
        }
        push_delimited_cell(&mut out, name, delim, quote_empty);
    }
    out.push('\n');
    let mut scratch = String::new();
    for row in batch.rows() {
        for (i, datum) in row.iter().enumerate() {
            if i > 0 {
                out.push(delim);
            }
            push_delimited_cell(&mut out, datum.text(&mut scratch), delim, quote_empty);
        }
        out.push('\n');
    }
    out
}

fn push_delimited_cell(out: &mut String, text: &str, delim: char, quote_empty: bool) {
    let needs_quote = (quote_empty && text.is_empty())
        || text.contains(delim)
        || text.contains('"')
        || text.contains('\n')
        || text.contains('\r');
    if !needs_quote {
        out.push_str(text);
        return;
    }
    out.push('"');
    for ch in text.chars() {
        if ch == '"' {
            out.push('"');
        }
        out.push(ch);
    }
    out.push('"');
}

fn format_markdown(batch: &RecordBatch) -> String {
    if batch.ncols() == 0 {
        return String::new();
    }
    let mut out = String::new();
    out.push('|');
    for name in batch.schema().names() {
        out.push(' ');
        push_md_cell(&mut out, name);
        out.push_str(" |");
    }
    out.push('\n');
    out.push('|');
    for _ in 0..batch.ncols() {
        out.push_str(" --- |");
    }
    out.push('\n');
    let mut scratch = String::new();
    for row in batch.rows() {
        out.push('|');
        for datum in row.iter() {
            out.push(' ');
            push_md_cell(&mut out, datum.text(&mut scratch));
            out.push_str(" |");
        }
        out.push('\n');
    }
    out
}

fn push_md_cell(out: &mut String, text: &str) {
    for ch in text.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '|' => out.push_str("\\|"),
            '\n' => out.push(' '),
            '\r' => {}
            _ => out.push(ch),
        }
    }
}
