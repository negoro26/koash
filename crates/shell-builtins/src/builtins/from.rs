use serde_json::Value as JsonVal;
use shell_core::Session;
use shell_core::value::{
    Code, Column, Datum, RecordBatch, Rows, Schema, StructuredDiagnostic, StructuredRecord, Value,
};

use super::common::text_lines;
use crate::builtin;
use shell_core::exec::builtin::{InputMode, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "from",
    description: "Parse structured input (from json, csv, tsv, lines)",
    input: InputMode::Bytes,
    ..Signature::BASE
};

builtin!(FromFormat, &SIGNATURE, run);

fn run(_session: &mut Session, args: &[String], input: Value) -> Run {
    let fmt = args.first().map(|s| s.as_str()).unwrap_or("json");
    let bytes = input.into_text_bytes();
    match fmt {
        "json" => parse_json(&bytes),
        "csv" => parse_delimited(&bytes, ','),
        "tsv" => parse_delimited(&bytes, '\t'),
        "lines" => parse_lines(&bytes),
        other => Err(StructuredDiagnostic::new(
            Code::Args,
            format!("unsupported `from` format `{other}`"),
            None,
            Some("formats: json, csv, tsv, lines".to_string()),
        )),
    }
}

fn not_json(why: &str) -> StructuredDiagnostic {
    StructuredDiagnostic::new(
        Code::Args,
        format!("from json: {why}"),
        None,
        Some("reads an array of objects, or one object per line".to_string()),
    )
}

fn parse_json(bytes: &[u8]) -> Result<Value, StructuredDiagnostic> {
    let text = String::from_utf8_lossy(bytes);
    let trimmed = text.trim();
    if trimmed.is_empty() {
        return Ok(Value::from_batch(RecordBatch::empty()));
    }
    // one document, or one object per line
    let rows = match serde_json::from_str::<JsonVal>(trimmed) {
        Ok(JsonVal::Array(rows)) => rows,
        Ok(row) => vec![row],
        Err(whole) => trimmed
            .lines()
            .filter(|line| !line.trim().is_empty())
            .map(serde_json::from_str)
            .collect::<Result<_, _>>()
            .map_err(|_| not_json(&whole.to_string()))?,
    };
    let objs = rows
        .into_iter()
        .map(|row| object_of(row).ok_or_else(|| not_json("a row is not an object")))
        .collect::<Result<_, _>>()?;
    Ok(Value::from_batch(batch_from_json_objects(objs)?))
}

fn object_of(value: JsonVal) -> Option<serde_json::Map<String, JsonVal>> {
    match value {
        JsonVal::Object(map) => Some(map),
        _ => None,
    }
}

fn parse_lines(bytes: &[u8]) -> Result<Value, StructuredDiagnostic> {
    static COLS: &[Column] = &[Column::new("line").text()];
    let mut rows = Rows::new(Schema::of(COLS));
    for line in text_lines(bytes) {
        let text = String::from_utf8_lossy(line);
        rows.push_with(|sink| sink.put_str(&text));
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}

fn parse_delimited(bytes: &[u8], delim: char) -> Result<Value, StructuredDiagnostic> {
    let text = String::from_utf8_lossy(bytes);
    let text = text.strip_prefix('\u{feff}').unwrap_or(&text);
    let records = split_delimited_records(text, delim);
    let Some((header, data)) = records.split_first().filter(|(head, _)| !head.is_empty()) else {
        return Ok(Value::from_batch(RecordBatch::empty()));
    };
    let schema = Schema::named(header.iter().map(String::as_str));
    let mut rows = Rows::new(schema);
    let ncols = header.len();
    for rec in data {
        rows.push_with(|sink| {
            for col in 0..ncols {
                match rec.get(col) {
                    Some(val) => put_inferred(sink, val),
                    None => sink.put(Datum::Null),
                }
            }
        });
    }
    Ok(Value::from_batch(rows.finish()))
}

fn put_inferred(sink: &mut shell_core::value::RowSink<'_>, raw: &str) {
    if raw == "true" {
        sink.put(Datum::Bool(true));
    } else if raw == "false" {
        sink.put(Datum::Bool(false));
    } else if let Ok(u) = raw.parse::<u64>() {
        sink.put(Datum::UInt(u));
    } else if let Ok(i) = raw.parse::<i64>() {
        sink.put(Datum::Int(i));
    } else if raw.contains(['.', 'e', 'E'])
        && let Ok(f) = raw.parse::<f64>()
        && f.is_finite()
    {
        sink.put(Datum::Float(f));
    } else {
        sink.put_str(raw);
    }
}

fn split_delimited_records(input: &str, delim: char) -> Vec<Vec<String>> {
    let mut rows = Vec::new();
    let mut row = Vec::new();
    let mut field = String::new();
    let mut in_quotes = false;
    let mut quoted = false;
    let mut chars = input.chars().peekable();

    while let Some(c) = chars.next() {
        if in_quotes {
            if c == '"' {
                if chars.peek() == Some(&'"') {
                    chars.next();
                    field.push('"');
                } else {
                    in_quotes = false;
                }
            } else {
                field.push(c);
            }
            continue;
        }
        match c {
            '"' if field.is_empty() => {
                in_quotes = true;
                quoted = true;
            }
            ch if ch == delim => {
                row.push(std::mem::take(&mut field));
            }
            '\r' | '\n' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                row.push(std::mem::take(&mut field));
                if row.len() > 1 || quoted || !row[0].is_empty() {
                    rows.push(std::mem::take(&mut row));
                } else {
                    row.clear();
                }
                quoted = false;
            }
            ch => field.push(ch),
        }
    }
    if !field.is_empty() || !row.is_empty() || quoted {
        row.push(field);
        rows.push(row);
    }
    rows
}

fn batch_from_json_objects(
    objs: Vec<serde_json::Map<String, JsonVal>>,
) -> Result<RecordBatch, StructuredDiagnostic> {
    let records: Vec<StructuredRecord> = objs
        .into_iter()
        .map(|map| map.into_iter().collect())
        .collect();
    Ok(RecordBatch::from_maps(records))
}
