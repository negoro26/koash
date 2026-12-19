mod batch;
mod cell;
mod datum;
mod fit;
mod json;
mod line;
mod redact;
mod rows;
mod schema;
mod text;
mod typed;

use std::fmt;
use std::io::Write;

use serde::{Deserialize, Serialize};
pub use shell_syntax::{Code, Status};
use shell_syntax::{Span, SyntaxError};

pub use crate::record;
pub use batch::{RecordBatch, Row, RowOrder};
pub use datum::Datum;
pub use fit::{TableStyle, render_fitted};
pub use json::{Records, StructuredRecord};
pub use line::Line;
pub use redact::{Redactor, SeenSecrets};
pub use rows::{CellValue, Record, RowSink, Rows};
pub use schema::{ColType, Column, Schema, TextForm};
pub use text::{batch_to_compact_sigil, render_batch_table};
pub use typed::{FileMode, OrBlank, UnixTime};

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Default)]
#[serde(rename_all = "snake_case")]
pub enum TaintLevel {
    #[default]
    TrustedLocal,
    UntrustedExternal,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct StructuredDiagnostic {
    pub code: Code,
    pub message: String,
    pub span: Option<Span>,
    pub hint: Option<String>,
}

impl fmt::Display for StructuredDiagnostic {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.code, self.message)
    }
}

impl std::error::Error for StructuredDiagnostic {}

impl StructuredDiagnostic {
    pub fn new(
        code: Code,
        message: impl Into<String>,
        span: Option<Span>,
        hint: Option<String>,
    ) -> Self {
        Self {
            code,
            message: message.into(),
            span,
            hint,
        }
    }

    pub fn from_io(code: Code, err: &std::io::Error, span: Option<Span>) -> Self {
        Self {
            code,
            message: err.to_string(),
            span,
            hint: None,
        }
    }
}

impl From<SyntaxError> for StructuredDiagnostic {
    fn from(err: SyntaxError) -> Self {
        Self {
            code: err.code,
            message: err.message,
            span: Some(err.span),
            hint: err.hint,
        }
    }
}

pub enum Value {
    Empty,
    Bytes(Vec<u8>),
    Batch(RecordBatch),
}

impl Value {
    pub fn from_batch(batch: RecordBatch) -> Self {
        Value::Batch(batch)
    }

    pub fn from_bytes(bytes: Vec<u8>) -> Self {
        Value::Bytes(bytes)
    }

    pub fn into_batch(self) -> RecordBatch {
        match self {
            Value::Empty => RecordBatch::empty(),
            Value::Batch(batch) => batch,
            Value::Bytes(bytes) => json::batch_from_raw_bytes(&bytes),
        }
    }

    pub fn into_raw_bytes(self) -> Vec<u8> {
        match self {
            Value::Empty => Vec::new(),
            Value::Bytes(bytes) => bytes,
            Value::Batch(batch) => {
                let mut out = Vec::new();
                batch.write_ndjson(&mut out);
                out
            }
        }
    }

    pub fn into_text_bytes(self) -> Vec<u8> {
        match self {
            Value::Batch(batch) => {
                let mut out = Vec::new();
                batch.write_lines(&mut out);
                out
            }
            other => other.into_raw_bytes(),
        }
    }

    pub fn render_tty(self, writer: &mut dyn Write, color: bool, width: Option<usize>) {
        match self {
            Value::Empty => {}
            Value::Bytes(bytes) => {
                let _ = writer.write_all(&bytes);
                let _ = writer.flush();
            }
            Value::Batch(batch) => render_batch_table(&batch, writer, color, width),
        }
    }
}

const CROCKFORD: &[u8; 32] = b"0123456789abcdefghjkmnpqrstvwxyz";

pub fn hashline_bytes(line: &[u8]) -> [u8; 3] {
    let trimmed = line.strip_suffix(b"\n").unwrap_or(line);
    let trimmed = trimmed.strip_suffix(b"\r").unwrap_or(trimmed);
    let mut h: u32 = 0x811c_9dc5;
    for &b in trimmed {
        h ^= b as u32;
        h = h.wrapping_mul(0x0100_0193);
    }
    let folded = (h & 0x7fff) ^ ((h >> 15) & 0x7fff) ^ (h >> 30);
    [
        CROCKFORD[(folded >> 10) as usize],
        CROCKFORD[((folded >> 5) & 0x1f) as usize],
        CROCKFORD[(folded & 0x1f) as usize],
    ]
}

pub fn hashline_tag(line: &str) -> String {
    let bytes = hashline_bytes(line.as_bytes());
    String::from_utf8_lossy(&bytes).into_owned()
}

pub fn is_hashline(batch: &RecordBatch) -> bool {
    batch.schema().names().eq(["file", "line", "hash", "text"])
}

#[cfg(test)]
mod tests {
    use super::{Line, hashline_tag};

    const TAG_VECTORS: &[(&str, &str)] = &[
        ("", "7zy"),
        ("alpha", "nnw"),
        ("fn main() {", "127"),
        ("    let x = 1;", "x6k"),
        ("\u{e9}t\u{e9} \u{20ac} \u{1f980}", "yf7"),
        ("trailing", "1dz"),
        ("trailing   ", "vp9"),
        ("\t", "w1w"),
    ];

    #[test]
    fn tags_match_independently_computed_vectors() {
        for (line, tag) in TAG_VECTORS {
            assert_eq!(hashline_tag(line), *tag, "{line:?}");
        }
    }

    #[test]
    fn line_tags_keep_the_vectors_for_valid_text_with_any_ending() {
        for (line, tag) in TAG_VECTORS {
            assert_eq!(
                Line::new(line.as_bytes()).tag().as_slice(),
                tag.as_bytes(),
                "{line:?}"
            );
            for ending in ["\n", "\r\n", "\r"] {
                let mut raw = String::from(*line);
                raw.push_str(ending);
                assert_eq!(
                    Line::new(raw.as_bytes()).tag().as_slice(),
                    tag.as_bytes(),
                    "{line:?} with {ending:?}"
                );
            }
        }
    }

    #[test]
    fn line_terminators_do_not_change_the_tag() {
        assert_eq!(hashline_tag("line\r\n"), "ech");
        assert_eq!(hashline_tag("line\n"), "ech");
        assert_eq!(hashline_tag("line"), "ech");
        assert_eq!(hashline_tag("\n"), hashline_tag(""));
        assert_eq!(hashline_tag("a\r\r\n"), "znt");
    }
}
