use std::borrow::Cow;
use std::ops::Range;

use super::cell::{Cell, span};
use super::line::{End, Verbatim};
use super::{Column, Datum, Redactor, Rows, Schema, StructuredRecord, TextForm, json};

#[derive(Debug, Clone)]
pub struct RecordBatch {
    schema: Schema,
    cells: Vec<Cell>,
    text: String,
    verbatim: Verbatim,
}

#[derive(Debug, Clone, Copy)]
pub struct Row<'a> {
    cells: &'a [Cell],
    text: &'a str,
    verbatim: &'a Verbatim,
    columns: &'a [Column],
}

impl<'a> Row<'a> {
    pub fn get(&self, col: usize) -> Datum<'a> {
        self.cells[col].datum(self.text, self.columns, col)
    }

    pub fn iter(&self) -> impl ExactSizeIterator<Item = Datum<'a>> + use<'a> {
        let (text, columns) = (self.text, self.columns);
        self.cells
            .iter()
            .enumerate()
            .map(move |(col, cell)| cell.datum(text, columns, col))
    }

    pub fn write_line(&self, cols: Range<usize>, out: &mut Vec<u8>, scratch: &mut String) {
        if cols.len() == 1 {
            out.extend_from_slice(self.get(cols.start).text(scratch).as_bytes());
            return;
        }
        for col in cols.clone() {
            if col != cols.start {
                out.push(b'\t');
            }
            write_tsv_field(out, self.get(col).text(scratch));
        }
    }

    pub fn write_text_line(&self, col: usize, out: &mut Vec<u8>, scratch: &mut String) {
        let Cell::Line {
            len,
            off,
            end,
            lossy,
        } = self.cells[col]
        else {
            out.extend_from_slice(self.get(col).text(scratch).as_bytes());
            out.push(b'\n');
            return;
        };
        let shown = span(self.text, len, off).as_bytes();
        let body = if lossy {
            self.verbatim.get(off).unwrap_or(shown)
        } else {
            shown
        };
        out.extend_from_slice(body);
        out.extend_from_slice(end.bytes());
    }

    pub fn line_bytes(&self, col: usize) -> Option<Cow<'a, [u8]>> {
        let Cell::Line {
            len,
            off,
            end,
            lossy,
        } = self.cells[col]
        else {
            return None;
        };
        let shown = span(self.text, len, off).as_bytes();
        let body = if lossy {
            self.verbatim.get(off).unwrap_or(shown)
        } else {
            shown
        };
        Some(if end.has_cr() {
            Cow::Owned([body, b"\r"].concat())
        } else {
            Cow::Borrowed(body)
        })
    }
}

#[derive(Debug)]
pub struct RowOrder(Vec<usize>);

impl RowOrder {
    pub fn reverse(mut self) -> Self {
        self.0.reverse();
        self
    }
}

impl RecordBatch {
    pub fn empty() -> Self {
        Self::from_parts(
            Schema::empty(),
            Vec::new(),
            String::new(),
            Verbatim::default(),
        )
    }

    pub(crate) fn from_parts(
        schema: Schema,
        cells: Vec<Cell>,
        text: String,
        verbatim: Verbatim,
    ) -> Self {
        Self {
            schema,
            cells,
            text,
            verbatim,
        }
    }

    pub fn set_text_form(&mut self, form: TextForm) {
        self.schema = std::mem::replace(&mut self.schema, Schema::empty()).with_text_form(form);
    }

    pub fn schema(&self) -> &Schema {
        &self.schema
    }

    pub fn ncols(&self) -> usize {
        self.schema.len()
    }

    pub fn nrows(&self) -> usize {
        self.cells.len().checked_div(self.schema.len()).unwrap_or(0)
    }

    pub fn is_empty(&self) -> bool {
        self.nrows() == 0
    }

    pub fn row(&self, idx: usize) -> Row<'_> {
        let ncols = self.schema.len();
        Row {
            cells: &self.cells[idx * ncols..(idx + 1) * ncols],
            text: &self.text,
            verbatim: &self.verbatim,
            columns: self.schema.columns(),
        }
    }

    pub fn col_index(&self, name: &str) -> Option<usize> {
        self.schema.index_of(name)
    }

    pub fn redact(&mut self, redactor: &Redactor) {
        if redactor.is_empty() {
            return;
        }
        self.schema.redact_names(redactor);
        let columns = self.schema.columns();
        let ncols = columns.len().max(1);
        let mut text = String::with_capacity(self.text.len());
        let mut verbatim = Verbatim::default();
        let mut scratch = String::new();
        for (at, cell) in self.cells.iter_mut().enumerate() {
            let (clean, is_json) = match *cell {
                Cell::Str { len, off } => (redactor.text(span(&self.text, len, off)), false),
                Cell::Json { len, off } => (redactor.json_text(span(&self.text, len, off)), true),
                Cell::Line {
                    len,
                    off,
                    end,
                    lossy,
                } => {
                    let clean = redactor.text(span(&self.text, len, off));
                    let (len, new_off) = (clean.len() as u32, text.len() as u64);
                    let kept = lossy && matches!(clean, Cow::Borrowed(_));
                    if let (true, Some(body)) = (kept, self.verbatim.get(off)) {
                        verbatim.push(new_off, body);
                    }
                    text.push_str(&clean);
                    *cell = Cell::Line {
                        len,
                        off: new_off,
                        end,
                        lossy: kept,
                    };
                    continue;
                }
                Cell::Int(_) | Cell::UInt(_) | Cell::Float(_) => {
                    let printed = (*cell)
                        .datum(&self.text, columns, at % ncols)
                        .text(&mut scratch);
                    if !redactor.masks(printed) {
                        continue;
                    }
                    (redactor.text(printed), false)
                }
                Cell::Null | Cell::Bool(_) => continue,
            };
            let (len, off) = (clean.len() as u32, text.len() as u64);
            text.push_str(&clean);
            *cell = if is_json {
                Cell::Json { len, off }
            } else {
                Cell::Str { len, off }
            };
        }
        self.text = text;
        self.verbatim = verbatim;
    }

    pub fn truncate_rows(&mut self, n: usize) {
        self.cells.truncate(n.min(self.nrows()) * self.schema.len());
    }

    pub fn tail_rows(&mut self, n: usize) {
        let drop = self.nrows().saturating_sub(n) * self.schema.len();
        if drop > 0 {
            self.cells = self.cells.split_off(drop);
        }
    }

    pub fn skip_rows(&mut self, n: usize) {
        let drop = n.min(self.nrows()) * self.schema.len();
        self.cells.drain(..drop);
    }

    pub fn reverse_rows(&mut self) {
        let (ncols, nrows) = (self.schema.len(), self.nrows());
        if ncols == 0 || nrows < 2 {
            return;
        }
        for i in 0..nrows / 2 {
            let j = nrows - 1 - i;
            let (head, tail) = self.cells.split_at_mut(j * ncols);
            head[i * ncols..(i + 1) * ncols].swap_with_slice(&mut tail[..ncols]);
        }
        self.end_lines();
    }

    pub fn end_lines(&mut self) {
        let Some(col) = self.schema.text_column() else {
            return;
        };
        let ncols = self.schema.len();
        for cell in self.cells.iter_mut().skip(col).step_by(ncols) {
            if let Cell::Line { end, .. } = cell {
                *end = match *end {
                    End::None => End::Lf,
                    End::Cr => End::CrLf,
                    ended => ended,
                };
            }
        }
    }

    pub fn rows(&self) -> impl ExactSizeIterator<Item = Row<'_>> {
        let (text, verbatim, columns) = (self.text.as_str(), &self.verbatim, self.schema.columns());
        self.cells
            .chunks_exact(self.schema.len().max(1))
            .map(move |cells| Row {
                cells,
                text,
                verbatim,
                columns,
            })
    }

    pub fn retain_rows(&mut self, mut keep: impl FnMut(Row<'_>) -> bool) {
        let ncols = self.schema.len();
        let mut write = 0;
        for read in 0..self.nrows() {
            let from = read * ncols;
            let row = Row {
                cells: &self.cells[from..from + ncols],
                text: &self.text,
                verbatim: &self.verbatim,
                columns: self.schema.columns(),
            };
            if !keep(row) {
                continue;
            }
            if write != read {
                self.cells.copy_within(from..from + ncols, write * ncols);
            }
            write += 1;
        }
        let dropped = write * ncols != self.cells.len();
        self.cells.truncate(write * ncols);
        if dropped {
            self.end_lines();
        }
    }

    pub fn order_by<'s, K: Ord>(&'s self, mut key: impl FnMut(Row<'s>) -> K) -> RowOrder {
        self.order_by_index(|_, row| key(row))
    }

    pub fn order_by_index<'s, K: Ord>(
        &'s self,
        mut key: impl FnMut(usize, Row<'s>) -> K,
    ) -> RowOrder {
        let mut keyed: Vec<(K, usize)> = self
            .rows()
            .enumerate()
            .map(|(idx, row)| (key(idx, row), idx))
            .collect();
        keyed.sort_by(|a, b| a.0.cmp(&b.0));
        RowOrder(keyed.into_iter().map(|(_, idx)| idx).collect())
    }

    pub fn take_rows(&mut self, order: RowOrder) {
        let ncols = self.schema.len();
        if order.0.len() != self.nrows() {
            return;
        }
        let mut cells = Vec::with_capacity(self.cells.len());
        for idx in order.0 {
            cells.extend_from_slice(&self.cells[idx * ncols..(idx + 1) * ncols]);
        }
        self.cells = cells;
        self.end_lines();
    }

    pub fn select_columns(&mut self, cols: &[usize]) {
        let (ncols, nrows) = (self.schema.len(), self.nrows());
        let mut cells = Vec::with_capacity(nrows * cols.len());
        for row in self.cells.chunks_exact(ncols.max(1)).take(nrows) {
            cells.extend(cols.iter().map(|&col| row[col]));
        }
        self.schema = self.schema.project(cols);
        self.cells = cells;
    }

    pub fn write_lines(&self, out: &mut Vec<u8>) {
        if let Some(form) = self.schema.text_form() {
            return form(self, out);
        }
        let mut scratch = String::new();
        if let Some(col) = self.schema.text_column() {
            for row in self.rows() {
                row.write_text_line(col, out, &mut scratch);
            }
            return;
        }
        let cols = 0..self.ncols();
        for row in self.rows() {
            row.write_line(cols.clone(), out, &mut scratch);
            out.push(b'\n');
        }
    }

    pub fn from_maps(records: Vec<StructuredRecord>) -> Self {
        if records.is_empty() {
            return Self::empty();
        }
        let mut names: Vec<&str> = Vec::new();
        for rec in &records {
            for k in rec.keys() {
                if !names.contains(&k.as_str()) {
                    names.push(k);
                }
            }
        }
        let schema = Schema::named(names);
        let mut rows = Rows::new(schema.clone());
        for mut rec in records {
            rows.push_with(|out| {
                for col in schema.names() {
                    match rec.remove(col) {
                        Some(v) => json::put_value(out, v),
                        None => out.put(Datum::Null),
                    }
                }
            });
        }
        rows.finish()
    }

    pub fn merged(batches: &[RecordBatch], rows: usize) -> Self {
        let mut names: Vec<Column> = Vec::new();
        let mut left = rows;
        for batch in batches {
            let (order, columns) = (json::name_order(batch), batch.schema.columns());
            for row in batch.rows().take(left) {
                for col in json::visible_columns(columns, &order, row) {
                    if !names.contains(&columns[col]) {
                        names.push(columns[col].clone());
                    }
                }
            }
            left = left.saturating_sub(batch.nrows());
        }

        let schema = Schema::from(names);
        let (ncols, merged_names) = (schema.len(), schema.columns().to_vec());
        let mut out = Rows::new(schema);
        let mut cells: Vec<Datum<'_>> = Vec::new();
        let mut left = rows;
        for batch in batches {
            let (order, columns) = (json::name_order(batch), batch.schema.columns());
            let slot: Vec<Option<usize>> = columns
                .iter()
                .map(|name| merged_names.iter().position(|n| n == name))
                .collect();
            for row in batch.rows().take(left) {
                cells.clear();
                cells.resize(ncols, Datum::Null);
                for col in json::visible_columns(columns, &order, row) {
                    if let Some(at) = slot[col] {
                        cells[at] = match row.get(col) {
                            Datum::Float(f) if !f.is_finite() => Datum::Null,
                            other => other,
                        };
                    }
                }
                out.push_with(|sink| cells.iter().for_each(|&cell| sink.put(cell)));
            }
            left = left.saturating_sub(batch.nrows());
        }
        out.finish()
    }
}

fn write_tsv_field(out: &mut Vec<u8>, text: &str) {
    for &byte in text.as_bytes() {
        match byte {
            b'\t' => out.extend_from_slice(b"\\t"),
            b'\n' => out.extend_from_slice(b"\\n"),
            b'\r' => out.extend_from_slice(b"\\r"),
            b'\\' => out.extend_from_slice(b"\\\\"),
            _ => out.push(byte),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::BTreeMap;

    use super::super::Line;
    use super::*;

    static COLUMNS: &[Column] = &[Column::new("n"), Column::new("text").text()];

    fn lines(raw: &[&[u8]], terminate: bool) -> RecordBatch {
        let mut rows = Rows::new(Schema::of(COLUMNS));
        for (n, raw) in raw.iter().enumerate() {
            rows.push_with(|sink| {
                sink.put(Datum::UInt(n as u64));
                let line = Line::new(raw);
                sink.put_line(&if terminate { line.terminated() } else { line });
            });
        }
        rows.finish()
    }

    fn text(batch: &RecordBatch) -> Vec<u8> {
        let mut out = Vec::new();
        batch.write_lines(&mut out);
        out
    }

    const MIXED: &[&[u8]] = &[
        b"a\r\n",
        b"b\n",
        b"\n",
        b"c\xff\xfe\r\n",
        b"d\x00e\n",
        b"tail\r",
    ];

    #[test]
    fn the_text_form_is_the_bytes_the_rows_were_built_from() {
        assert_eq!(text(&lines(MIXED, false)), MIXED.concat());
    }

    #[test]
    fn the_display_column_has_no_ending_and_no_invalid_bytes() {
        let batch = lines(MIXED, false);
        let shown: Vec<_> = batch
            .rows()
            .map(|row| row.get(1).as_str().map(str::to_string))
            .collect();
        let want = ["a", "b", "", "c\u{fffd}\u{fffd}", "d\0e", "tail"].map(|s| Some(s.to_string()));
        assert_eq!(shown, want);
    }

    #[test]
    fn rows_that_leave_their_place_end_their_open_line() {
        let open: &[&[u8]] = &[b"a\n", b"b"];
        let mut reversed = lines(open, false);
        reversed.reverse_rows();
        assert_eq!(text(&reversed), b"b\na\n");
        let mut kept = lines(&[b"x\n", b"y\n", b"z"], false);
        kept.retain_rows(|row| row.get(0) != Datum::UInt(1));
        assert_eq!(text(&kept), b"x\nz\n");
        let mut whole = lines(open, false);
        whole.retain_rows(|_| true);
        assert_eq!(text(&whole), b"a\nb");
    }

    #[test]
    fn windows_of_rows_keep_the_endings_they_had() {
        let mut batch = lines(MIXED, false);
        batch.skip_rows(3);
        assert_eq!(text(&batch), MIXED[3..].concat());
        batch.truncate_rows(2);
        assert_eq!(text(&batch), MIXED[3..5].concat());
    }

    #[test]
    fn redaction_masks_the_text_form_and_keeps_the_endings() {
        let redactor = Redactor::from_env(&BTreeMap::from([(
            "API_TOKEN".into(),
            "s3cr3t-value".into(),
        )]));
        let raw: &[&[u8]] = &[
            b"key s3cr3t-value\r\n",
            b"\xff s3cr3t-value\n",
            b"\xff plain\n",
        ];
        let mut batch = lines(raw, false);
        batch.redact(&redactor);
        let out = text(&batch);
        assert!(!String::from_utf8_lossy(&out).contains("s3cr3t"), "{out:?}");
        assert!(
            out.starts_with(b"key ") && out.windows(2).any(|w| w == b"\r\n"),
            "{out:?}"
        );
        assert!(out.ends_with(b"\xff plain\n"), "{out:?}");
    }
}
