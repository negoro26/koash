use std::io::Write;

use super::RecordBatch;
use super::fit::{TableStyle, plain_cell, render_fitted};

pub fn render_batch_table(
    batch: &RecordBatch,
    writer: &mut dyn Write,
    color: bool,
    width: Option<usize>,
) {
    render_fitted(
        batch,
        writer,
        color,
        width.unwrap_or(usize::MAX),
        &TableStyle::PLAIN,
        plain_cell,
    );
}

pub fn batch_to_compact_sigil(batch: &RecordBatch) -> String {
    if batch.is_empty() {
        return String::new();
    }
    let mut out = String::from("@schema:");
    for (i, col) in batch.schema().names().enumerate() {
        if i > 0 {
            out.push('|');
        }
        out.push_str(col);
    }
    out.push('\n');
    let mut scratch = String::new();
    for row in batch.rows() {
        for (c, cell) in row.iter().enumerate() {
            if c > 0 {
                out.push('¦');
            }
            if !cell.is_null() {
                let text = cell.text(&mut scratch);
                if text.contains('\n') {
                    out.push_str(&text.replace('\n', "\\n"));
                } else {
                    out.push_str(text);
                }
            }
        }
        out.push('\n');
    }
    out
}
