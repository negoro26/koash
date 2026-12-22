use std::collections::BTreeMap;
use std::io::{self, Write};
use std::slice;

use serde::ser::{Serialize, SerializeMap, SerializeSeq, Serializer};

use super::{Column, Datum, RecordBatch, Row, RowSink};

#[inline]
fn swar_needs_escape(word: u64) -> bool {
    const LO: u64 = 0x0101_0101_0101_0101;
    const HI: u64 = 0x8080_8080_8080_8080;
    const CTRL: u64 = 0x2020_2020_2020_2020;
    const QUOTE: u64 = 0x2222_2222_2222_2222;
    const SLASH: u64 = 0x5c5c_5c5c_5c5c_5c5c;
    let ctrl = word.wrapping_sub(CTRL) & !word;
    let q = word ^ QUOTE;
    let quote = q.wrapping_sub(LO) & !q;
    let s = word ^ SLASH;
    let slash = s.wrapping_sub(LO) & !s;
    ((ctrl | quote | slash) & HI) != 0
}

#[inline]
fn find_json_escape(bytes: &[u8]) -> Option<usize> {
    let mut i = 0;
    while i + 8 <= bytes.len() {
        let chunk: [u8; 8] = [
            bytes[i],
            bytes[i + 1],
            bytes[i + 2],
            bytes[i + 3],
            bytes[i + 4],
            bytes[i + 5],
            bytes[i + 6],
            bytes[i + 7],
        ];
        if swar_needs_escape(u64::from_ne_bytes(chunk)) {
            break;
        }
        i += 8;
    }
    while i < bytes.len() {
        let b = bytes[i];
        if b < 0x20 || b == b'"' || b == b'\\' {
            return Some(i);
        }
        i += 1;
    }
    None
}

#[cold]
#[inline(never)]
fn write_json_str_escaped(out: &mut impl Write, bytes: &[u8], first: usize) -> io::Result<()> {
    let mut start = 0;
    let mut i = first;
    while i < bytes.len() {
        let b = bytes[i];
        let esc: &[u8] = match b {
            b'"' => b"\\\"",
            b'\\' => b"\\\\",
            0x08 => b"\\b",
            0x0c => b"\\f",
            b'\n' => b"\\n",
            b'\r' => b"\\r",
            b'\t' => b"\\t",
            0..=0x1f => {
                if start < i {
                    out.write_all(&bytes[start..i])?;
                }
                let hex = b"0123456789abcdef";
                let buf = [
                    b'\\',
                    b'u',
                    b'0',
                    b'0',
                    hex[(b >> 4) as usize],
                    hex[(b & 0x0f) as usize],
                ];
                out.write_all(&buf)?;
                start = i + 1;
                i += 1;
                continue;
            }
            _ => {
                if let Some(rel) = find_json_escape(&bytes[i + 1..]) {
                    i += 1 + rel;
                    continue;
                }
                break;
            }
        };
        if start < i {
            out.write_all(&bytes[start..i])?;
        }
        out.write_all(esc)?;
        start = i + 1;
        match find_json_escape(&bytes[start..]) {
            Some(rel) => i = start + rel,
            None => break,
        }
    }
    if start < bytes.len() {
        out.write_all(&bytes[start..])?;
    }
    out.write_all(b"\"")
}

#[inline]
pub fn write_json_str(out: &mut impl Write, s: &str) -> io::Result<()> {
    out.write_all(b"\"")?;
    let bytes = s.as_bytes();
    if let Some(first) = find_json_escape(bytes) {
        return write_json_str_escaped(out, bytes, first);
    }
    out.write_all(bytes)?;
    out.write_all(b"\"")
}

pub fn write_u64_ascii(out: &mut impl Write, mut n: u64) -> io::Result<()> {
    let mut buf = [0u8; 20];
    let mut pos = buf.len();
    loop {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
        if n == 0 {
            break;
        }
    }
    out.write_all(&buf[pos..])
}

fn write_i64_ascii(out: &mut impl Write, n: i64) -> io::Result<()> {
    if n < 0 {
        out.write_all(b"-")?;
    }
    write_u64_ascii(out, n.unsigned_abs())
}

#[cold]
#[inline(never)]
fn write_datum_pretty_slow(out: &mut impl Write, datum: Datum<'_>) -> io::Result<()> {
    let formatted =
        serde_json::to_string_pretty(&datum).map_err(|e| io::Error::other(e.to_string()))?;
    if formatted.contains('\n') {
        for (idx, line) in formatted.split('\n').enumerate() {
            if idx > 0 {
                out.write_all(b"\n    ")?;
            }
            out.write_all(line.as_bytes())?;
        }
        Ok(())
    } else {
        out.write_all(formatted.as_bytes())
    }
}

#[cold]
#[inline(never)]
fn write_datum_compact_slow(out: &mut impl Write, datum: Datum<'_>) -> io::Result<()> {
    let formatted = serde_json::to_string(&datum).map_err(|e| io::Error::other(e.to_string()))?;
    out.write_all(formatted.as_bytes())
}

fn write_datum_pretty(out: &mut impl Write, datum: Datum<'_>) -> io::Result<()> {
    match datum {
        Datum::Null => out.write_all(b"null"),
        Datum::Bool(true) => out.write_all(b"true"),
        Datum::Bool(false) => out.write_all(b"false"),
        Datum::Int(n) => write_i64_ascii(out, n),
        Datum::UInt(n) => write_u64_ascii(out, n),
        Datum::Str(text) => write_json_str(out, text),
        Datum::Time(time) => write_json_str(out, &time.to_string()),
        Datum::Mode(mode) => write_json_str(out, &mode.to_string()),
        Datum::Float(_) | Datum::Json(_) => write_datum_pretty_slow(out, datum),
    }
}

fn write_datum_compact(out: &mut impl Write, datum: Datum<'_>) -> io::Result<()> {
    match datum {
        Datum::Null => out.write_all(b"null"),
        Datum::Bool(true) => out.write_all(b"true"),
        Datum::Bool(false) => out.write_all(b"false"),
        Datum::Int(n) => write_i64_ascii(out, n),
        Datum::UInt(n) => write_u64_ascii(out, n),
        Datum::Str(text) => write_json_str(out, text),
        Datum::Time(time) => write_json_str(out, &time.to_string()),
        Datum::Mode(mode) => write_json_str(out, &mode.to_string()),
        Datum::Float(_) | Datum::Json(_) => write_datum_compact_slow(out, datum),
    }
}

pub type StructuredRecord = BTreeMap<String, serde_json::Value>;

pub(crate) fn batch_from_raw_bytes(bytes: &[u8]) -> RecordBatch {
    let text = String::from_utf8_lossy(bytes);
    let mut records = Vec::new();
    for line in text.lines() {
        let rec: StructuredRecord = match serde_json::from_str::<serde_json::Value>(line) {
            Ok(serde_json::Value::Object(map)) => map.into_iter().collect(),
            _ => {
                let mut rec = StructuredRecord::new();
                rec.insert(
                    "line".to_string(),
                    serde_json::Value::String(line.to_string()),
                );
                rec
            }
        };
        records.push(rec);
    }
    RecordBatch::from_maps(records)
}

pub(crate) fn put_value(out: &mut RowSink<'_>, value: serde_json::Value) {
    match value {
        serde_json::Value::Null => out.put(Datum::Null),
        serde_json::Value::Bool(b) => out.put(Datum::Bool(b)),
        serde_json::Value::Number(n) => out.put(if let Some(u) = n.as_u64() {
            Datum::UInt(u)
        } else if let Some(i) = n.as_i64() {
            Datum::Int(i)
        } else {
            Datum::Float(n.as_f64().unwrap_or(0.0))
        }),
        serde_json::Value::String(s) => out.put_str(&s),
        nested => out.put(Datum::Json(&nested.to_string())),
    }
}

impl Serialize for Datum<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        match *self {
            Datum::Null => s.serialize_unit(),
            Datum::Bool(b) => s.serialize_bool(b),
            Datum::Int(n) => s.serialize_i64(n),
            Datum::UInt(n) => s.serialize_u64(n),
            Datum::Float(n) => s.serialize_f64(n),
            Datum::Str(text) => s.serialize_str(text),
            Datum::Json(text) => match serde_json::from_str::<serde_json::Value>(text) {
                Ok(value) => value.serialize(s),
                Err(_) => s.serialize_unit(),
            },
            Datum::Time(time) => s.collect_str(&time),
            Datum::Mode(mode) => s.collect_str(&mode),
        }
    }
}

pub(crate) fn name_order(batch: &RecordBatch) -> Vec<usize> {
    let columns = batch.schema().columns();
    let mut order: Vec<usize> = (0..columns.len()).collect();
    order.sort_by_key(|&a| columns[a].name());
    order
}

pub(crate) fn visible_columns<'a>(
    columns: &'a [Column],
    order: &'a [usize],
    row: Row<'a>,
) -> impl Iterator<Item = usize> + 'a {
    let mut rest = order;
    std::iter::from_fn(move || {
        while let Some(&first) = rest.first() {
            let name = &columns[first];
            let same = rest.iter().take_while(|&&c| columns[c] == *name).count();
            let (group, tail) = rest.split_at(same);
            rest = tail;
            if let Some(&col) = group.iter().rev().find(|&&c| !row.get(c).is_null()) {
                return Some(col);
            }
        }
        None
    })
}

struct JsonRow<'a> {
    columns: &'a [Column],
    order: &'a [usize],
    row: Row<'a>,
}

impl<'a> JsonRow<'a> {
    fn of(batch: &'a RecordBatch, order: &'a [usize], row: Row<'a>) -> Self {
        Self {
            columns: batch.schema().columns(),
            order,
            row,
        }
    }
}

impl Serialize for JsonRow<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut map = s.serialize_map(None)?;
        for col in visible_columns(self.columns, self.order, self.row) {
            map.serialize_entry(self.columns[col].name(), &self.row.get(col))?;
        }
        map.end()
    }
}

#[derive(Debug, Clone, Copy)]
pub struct Records<'a> {
    batches: &'a [RecordBatch],
    limit: usize,
}

impl<'a> Records<'a> {
    pub fn of(batches: &'a [RecordBatch]) -> Self {
        Self {
            batches,
            limit: usize::MAX,
        }
    }

    pub fn take(self, rows: usize) -> Self {
        Self {
            limit: self.limit.min(rows),
            ..self
        }
    }

    pub fn len(&self) -> usize {
        self.batches
            .iter()
            .map(RecordBatch::nrows)
            .sum::<usize>()
            .min(self.limit)
    }

    pub fn is_empty(&self) -> bool {
        self.len() == 0
    }

    pub fn json_lines(&self) -> impl Iterator<Item = String> + 'a {
        self.batches
            .iter()
            .flat_map(|batch| {
                let order = name_order(batch);
                batch.rows().map(move |row| {
                    let json = JsonRow::of(batch, &order, row);
                    serde_json::to_string(&json).unwrap_or_default()
                })
            })
            .take(self.limit)
    }
}

impl Serialize for Records<'_> {
    fn serialize<S: Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(self.len()))?;
        let mut left = self.limit;
        for batch in self.batches {
            let order = name_order(batch);
            for row in batch.rows().take(left) {
                seq.serialize_element(&JsonRow::of(batch, &order, row))?;
                left -= 1;
            }
        }
        seq.end()
    }
}

impl RecordBatch {
    pub fn records(&self) -> Records<'_> {
        Records::of(slice::from_ref(self))
    }

    pub fn write_pretty_json(&self, out: &mut impl Write) -> io::Result<()> {
        if self.is_empty() {
            return out.write_all(b"[]\n");
        }
        let columns = self.schema().columns();
        let order = name_order(self);
        let mut groups: Vec<(Vec<u8>, Vec<usize>)> = Vec::new();
        let mut rest = order.as_slice();
        while let Some(&first) = rest.first() {
            let name = &columns[first];
            let same = rest.iter().take_while(|&&c| columns[c] == *name).count();
            let (group, tail) = rest.split_at(same);
            rest = tail;
            let mut prefix = Vec::with_capacity(name.name().len() + 8);
            prefix.extend_from_slice(b"    ");
            write_json_str(&mut prefix, name.name())?;
            prefix.extend_from_slice(b": ");
            groups.push((prefix, group.to_vec()));
        }
        out.write_all(b"[\n")?;
        for (row_idx, row) in self.rows().enumerate() {
            if row_idx > 0 {
                out.write_all(b",\n")?;
            }
            let mut first_field = true;
            for (prefix, group) in &groups {
                let col = match group.as_slice() {
                    [only] => (!row.get(*only).is_null()).then_some(*only),
                    many => many.iter().rev().copied().find(|&c| !row.get(c).is_null()),
                };
                if let Some(col) = col {
                    if first_field {
                        out.write_all(b"  {\n")?;
                        first_field = false;
                    } else {
                        out.write_all(b",\n")?;
                    }
                    out.write_all(prefix)?;
                    write_datum_pretty(out, row.get(col))?;
                }
            }
            if first_field {
                out.write_all(b"  {}")?;
            } else {
                out.write_all(b"\n  }")?;
            }
        }
        out.write_all(b"\n]\n")
    }

    pub fn write_compact_json(&self, out: &mut impl Write) -> io::Result<()> {
        if self.is_empty() {
            return out.write_all(b"[]\n");
        }
        let columns = self.schema().columns();
        let order = name_order(self);
        let mut groups: Vec<(Vec<u8>, Vec<usize>)> = Vec::new();
        let mut rest = order.as_slice();
        while let Some(&first) = rest.first() {
            let name = &columns[first];
            let same = rest.iter().take_while(|&&c| columns[c] == *name).count();
            let (group, tail) = rest.split_at(same);
            rest = tail;
            let mut prefix = Vec::with_capacity(name.name().len() + 4);
            write_json_str(&mut prefix, name.name())?;
            prefix.push(b':');
            groups.push((prefix, group.to_vec()));
        }
        out.write_all(b"[")?;
        for (row_idx, row) in self.rows().enumerate() {
            if row_idx > 0 {
                out.write_all(b",")?;
            }
            out.write_all(b"{")?;
            let mut first_field = true;
            for (prefix, group) in &groups {
                let col = match group.as_slice() {
                    [only] => (!row.get(*only).is_null()).then_some(*only),
                    many => many.iter().rev().copied().find(|&c| !row.get(c).is_null()),
                };
                if let Some(col) = col {
                    if !first_field {
                        out.write_all(b",")?;
                    }
                    first_field = false;
                    out.write_all(prefix)?;
                    write_datum_compact(out, row.get(col))?;
                }
            }
            out.write_all(b"}")?;
        }
        out.write_all(b"]\n")
    }

    pub fn write_toon(&self, out: &mut impl Write) -> io::Result<()> {
        if self.is_empty() || self.ncols() == 0 {
            return out.write_all(b"[0]:\n");
        }
        out.write_all(b"[")?;
        write_u64_ascii(out, self.nrows() as u64)?;
        out.write_all(b"]{")?;
        for (i, name) in self.schema().names().enumerate() {
            if i > 0 {
                out.write_all(b",")?;
            }
            write_toon_key(out, name)?;
        }
        out.write_all(b"}:\n")?;
        for row in self.rows() {
            out.write_all(b"  ")?;
            for (i, datum) in row.iter().enumerate() {
                if i > 0 {
                    out.write_all(b",")?;
                }
                write_toon_cell(out, datum)?;
            }
            out.write_all(b"\n")?;
        }
        Ok(())
    }

    pub fn write_ndjson(&self, out: &mut Vec<u8>) {
        let order = name_order(self);
        for row in self.rows() {
            let json = JsonRow::of(self, &order, row);
            if serde_json::to_writer(&mut *out, &json).is_ok() {
                out.push(b'\n');
            }
        }
    }
}

fn toon_needs_quote(s: &str) -> bool {
    let bytes = s.as_bytes();
    if bytes.is_empty()
        || bytes[0].is_ascii_whitespace()
        || bytes[bytes.len() - 1].is_ascii_whitespace()
        || matches!(bytes[0], b'-' | b'[' | b'{')
        || matches!(s, "true" | "false" | "null")
    {
        return true;
    }
    bytes
        .iter()
        .any(|&b| b < 0x20 || matches!(b, b',' | b':' | b'"' | b'\\'))
}

fn write_toon_key(out: &mut impl Write, key: &str) -> io::Result<()> {
    if toon_needs_quote(key) {
        write_json_str(out, key)
    } else {
        out.write_all(key.as_bytes())
    }
}

fn write_toon_cell(out: &mut impl Write, datum: Datum<'_>) -> io::Result<()> {
    match datum {
        Datum::Null => out.write_all(b"null"),
        Datum::Bool(true) => out.write_all(b"true"),
        Datum::Bool(false) => out.write_all(b"false"),
        Datum::Int(n) => write_i64_ascii(out, n),
        Datum::UInt(n) => write_u64_ascii(out, n),
        Datum::Str(text) => {
            if toon_needs_quote(text) {
                write_json_str(out, text)
            } else {
                out.write_all(text.as_bytes())
            }
        }
        Datum::Time(time) => out.write_all(time.to_string().as_bytes()),
        Datum::Mode(mode) => out.write_all(mode.to_string().as_bytes()),
        Datum::Float(_) | Datum::Json(_) => write_datum_compact_slow(out, datum),
    }
}

#[cfg(test)]
#[path = "../../tests/unit/value/json.rs"]
mod tests;
