use std::borrow::Cow;
use std::io::{BufWriter, Write};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use super::{Column, Datum, RecordBatch, Row};

pub type CellText = for<'s> fn(Datum<'s>, &'s mut String) -> &'s str;

const ELLIPSIS: &str = "…";
const COLOR_HEADER: &[u8] = b"\x1b[1;36m";
const COLOR_DIR: &[u8] = b"\x1b[1;94m";
const COLOR_EXEC: &[u8] = b"\x1b[1;32m";
const COLOR_LINK: &[u8] = b"\x1b[35m";
const COLOR_DOT: &[u8] = b"\x1b[2m";
const COLOR_RESET: &[u8] = b"\x1b[0m";
const SPACES: &[u8] = b"                                                                ";

#[derive(Debug, Clone, Copy)]
pub struct TableStyle {
    gap: &'static str,
    rule: &'static str,
    rule_gap: &'static str,
    plain: bool,
}

impl TableStyle {
    pub const PLAIN: TableStyle = TableStyle {
        gap: "  ",
        rule: "-",
        rule_gap: "  ",
        plain: true,
    };
    pub const BOX: TableStyle = TableStyle {
        gap: " │ ",
        rule: "─",
        rule_gap: "─┼─",
        plain: false,
    };
}

fn clean(text: &str) -> Cow<'_, str> {
    if text.chars().any(char::is_control) {
        Cow::Owned(
            text.chars()
                .map(|c| if c.is_control() { '?' } else { c })
                .collect(),
        )
    } else {
        Cow::Borrowed(text)
    }
}

fn prefix_end(text: &str, budget: usize) -> usize {
    let mut used = 0;
    let mut end = 0;
    for (at, ch) in text.char_indices() {
        let next = used + ch.width().unwrap_or(0);
        if next > budget {
            break;
        }
        used = next;
        end = at + ch.len_utf8();
    }
    end
}

fn write_spaces<W: Write>(w: &mut W, count: usize) {
    let mut left = count;
    while left > 0 {
        let n = left.min(SPACES.len());
        let _ = w.write_all(&SPACES[..n]);
        left -= n;
    }
}

fn write_rule<W: Write>(w: &mut W, rule: &str, count: usize) {
    for _ in 0..count {
        let _ = w.write_all(rule.as_bytes());
    }
}

fn write_clipped<W: Write>(w: &mut W, text: &str, width: usize) -> usize {
    let text = clean(text);
    let natural = text.width();
    if natural <= width {
        let _ = w.write_all(text.as_bytes());
        return natural;
    }
    let end = prefix_end(&text, width.saturating_sub(1));
    let _ = w.write_all(&text.as_bytes()[..end]);
    let _ = w.write_all(ELLIPSIS.as_bytes());
    text[..end].width() + 1
}

fn write_text<W: Write>(w: &mut W, text: &str, width: usize, color: bool, pad: bool) {
    if color {
        let _ = w.write_all(COLOR_HEADER);
    }
    let written = write_clipped(w, text, width);
    if color {
        let _ = w.write_all(COLOR_RESET);
    }
    if pad {
        write_spaces(w, width.saturating_sub(written));
    }
}

fn shrink(natural: &[usize], avail: usize) -> Vec<usize> {
    if natural.iter().sum::<usize>() <= avail {
        return natural.to_vec();
    }
    let capped = |cap: usize| natural.iter().map(|&w| w.min(cap)).sum::<usize>();
    let mut cap = *natural.iter().max().unwrap_or(&1);
    while cap > 1 && capped(cap) > avail {
        cap -= 1;
    }
    let mut slack = avail - capped(cap);
    natural
        .iter()
        .map(|&w| {
            if w > cap && slack > 0 {
                slack -= 1;
                cap + 1
            } else {
                w.min(cap)
            }
        })
        .collect()
}

fn wrap(text: &str, width: usize) -> Vec<String> {
    let text = clean(text);
    let mut lines = Vec::new();
    let mut line = String::new();
    let mut used = 0;
    for word in text.split(' ').filter(|w| !w.is_empty()) {
        let mut word = word;
        loop {
            let sep = usize::from(!line.is_empty());
            let w = word.width();
            if used + sep + w <= width {
                if sep == 1 {
                    line.push(' ');
                }
                line.push_str(word);
                used += sep + w;
                break;
            }
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
                used = 0;
                continue;
            }
            let end = match prefix_end(word, width) {
                0 => word.chars().next().map_or(0, char::len_utf8),
                end => end,
            };
            lines.push(word[..end].to_string());
            word = &word[end..];
            if word.is_empty() {
                break;
            }
        }
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

const LS_SCHEMA: [&str; 6] = ["ext", "kind", "modified", "name", "permissions", "size"];
const LS_HEADERS: [&str; 4] = ["mode", "modified", "size", "name"];
const LS_KIND: usize = 1;
const LS_MODIFIED: usize = 2;
const LS_NAME: usize = 3;
const LS_MODE: usize = 4;
const LS_SIZE: usize = 5;

#[derive(Clone, Copy)]
struct Look<'a> {
    color: bool,
    style: &'a TableStyle,
    text: CellText,
    ls: bool,
}

impl Look<'_> {
    fn ncols(&self, batch: &RecordBatch) -> usize {
        if self.ls {
            LS_HEADERS.len()
        } else {
            batch.ncols()
        }
    }

    fn header<'b>(&self, columns: &'b [Column], col: usize) -> &'b str {
        if self.ls {
            LS_HEADERS[col]
        } else {
            columns[col].name()
        }
    }

    fn right_aligned(&self, col: usize) -> bool {
        self.ls && col == 2
    }

    fn cell<'s>(&self, row: &Row<'s>, col: usize, scratch: &'s mut String) -> &'s str {
        if !self.ls {
            return (self.text)(row.get(col), scratch);
        }
        let kind = row.get(LS_KIND).as_str().unwrap_or("file");
        scratch.clear();
        match col {
            0 => match row.get(LS_MODE) {
                Datum::Mode(m) => {
                    scratch.push_str(&m.unix_mode(kind));
                    scratch.as_str()
                }
                _ => "----------",
            },
            1 => match row.get(LS_MODIFIED) {
                Datum::Time(t) => {
                    scratch.push_str(&t.human_datetime());
                    scratch.as_str()
                }
                _ => "",
            },
            2 => match row.get(LS_SIZE) {
                Datum::UInt(n) if kind != "dir" => {
                    format_human_size(n, scratch);
                    scratch.as_str()
                }
                Datum::Int(n) if kind != "dir" => {
                    format_human_size(n.max(0) as u64, scratch);
                    scratch.as_str()
                }
                _ => "",
            },
            _ => {
                let name = row.get(LS_NAME).as_str().unwrap_or("");
                if kind == "dir" && !name.ends_with('/') {
                    scratch.push_str(name);
                    scratch.push('/');
                    scratch.as_str()
                } else {
                    name
                }
            }
        }
    }

    fn paint(&self, row: &Row<'_>, col: usize) -> Option<&'static [u8]> {
        if !self.ls || !self.color || col != 3 {
            return None;
        }
        let kind = row.get(LS_KIND).as_str().unwrap_or("file");
        let name = row.get(LS_NAME).as_str().unwrap_or("");
        let bits = match row.get(LS_MODE) {
            Datum::Mode(m) => m.0,
            _ => 0,
        };
        let base = name.rsplit('/').next().unwrap_or(name);
        match (kind, bits & 0o111 != 0, base.starts_with('.')) {
            ("dir", _, _) => Some(COLOR_DIR),
            ("symlink", _, _) => Some(COLOR_LINK),
            (_, true, _) => Some(COLOR_EXEC),
            (_, _, true) => Some(COLOR_DOT),
            _ => None,
        }
    }
}

fn write_cell<W: Write>(
    w: &mut W,
    text: &str,
    width: usize,
    (right, paint, pad): (bool, Option<&[u8]>, bool),
) {
    if right {
        let text = clean(text);
        write_spaces(w, width.saturating_sub(text.width()));
        write_clipped(w, &text, width);
        return;
    }
    if let Some(ansi) = paint {
        let _ = w.write_all(ansi);
    }
    let written = write_clipped(w, text, width);
    if paint.is_some() {
        let _ = w.write_all(COLOR_RESET);
    }
    if pad {
        write_spaces(w, width.saturating_sub(written));
    }
}

pub fn render_fitted(
    batch: &RecordBatch,
    writer: &mut dyn Write,
    color: bool,
    width: usize,
    style: &TableStyle,
    text: CellText,
) {
    let look = Look {
        color,
        style,
        text,
        ls: style.plain && is_ls_batch(batch),
    };
    render_table(batch, writer, width, &look);
}

fn render_table(batch: &RecordBatch, writer: &mut dyn Write, width: usize, look: &Look<'_>) {
    let ncols = look.ncols(batch);
    if ncols == 0 || batch.nrows() == 0 {
        return;
    }
    let width = width.max(1);
    let gap_width = look.style.gap.width();
    let columns = batch.schema().columns();

    let mut natural: Vec<usize> = (0..ncols)
        .map(|c| clean(look.header(columns, c)).width())
        .collect();
    let mut scratch = String::new();
    for row in batch.rows() {
        for (c, width) in natural.iter_mut().enumerate() {
            *width = (*width).max(clean(look.cell(&row, c, &mut scratch)).width());
        }
    }

    let mut bw = BufWriter::with_capacity(8192, writer);
    let total = natural.iter().sum::<usize>() + gap_width * (ncols - 1);
    let all: Vec<usize> = (0..ncols).collect();
    if total <= width {
        write_grid(&mut bw, batch, &all, &natural, look);
    } else if batch.nrows() == 1 && ncols > 1 && width >= gap_width + 3 {
        write_record(&mut bw, batch, width, look);
    } else {
        let max_cols = ((width + gap_width) / (1 + gap_width)).max(1);
        let shown = if look.ls {
            match max_cols {
                1 => vec![3],
                2 => vec![2, 3],
                3 => vec![0, 2, 3],
                _ => all,
            }
        } else {
            let mut shown = all;
            let has_detail = columns.iter().any(|c| c.is_detail());
            if has_detail && shown.len() > columns.iter().filter(|c| c.is_detail()).count() {
                shown.retain(|&c| !columns[c].is_detail());
            }
            shown.truncate(max_cols);
            shown
        };
        let avail = width.saturating_sub(gap_width * (shown.len() - 1));
        let nat: Vec<usize> = shown.iter().map(|&c| natural[c]).collect();
        let widths = shrink(&nat, avail);
        write_grid(&mut bw, batch, &shown, &widths, look);
    }
    let _ = bw.flush();
}

fn write_grid<W: Write>(
    w: &mut W,
    batch: &RecordBatch,
    shown: &[usize],
    widths: &[usize],
    look: &Look<'_>,
) {
    let columns = batch.schema().columns();
    let last = shown.len() - 1;
    for (i, &c) in shown.iter().enumerate() {
        if i > 0 {
            let _ = w.write_all(look.style.gap.as_bytes());
        }
        let name = look.header(columns, c);
        if look.right_aligned(c) {
            write_cell(w, name, widths[i], (true, None, false));
        } else {
            write_text(w, name, widths[i], look.color, i != last);
        }
    }
    let _ = w.write_all(b"\n");
    for (i, &width) in widths.iter().enumerate() {
        if i > 0 {
            let _ = w.write_all(look.style.rule_gap.as_bytes());
        }
        write_rule(w, look.style.rule, width);
    }
    let _ = w.write_all(b"\n");
    let mut scratch = String::new();
    for row in batch.rows() {
        for (i, &c) in shown.iter().enumerate() {
            if i > 0 {
                let _ = w.write_all(look.style.gap.as_bytes());
            }
            let cell = look.cell(&row, c, &mut scratch);
            let decor = (look.right_aligned(c), look.paint(&row, c), i != last);
            write_cell(w, cell, widths[i], decor);
        }
        let _ = w.write_all(b"\n");
    }
}

fn write_record<W: Write>(w: &mut W, batch: &RecordBatch, width: usize, look: &Look<'_>) {
    let columns = batch.schema().columns();
    let ncols = look.ncols(batch);
    let gap_width = look.style.gap.width();
    let longest = (0..ncols)
        .map(|c| clean(look.header(columns, c)).width())
        .max()
        .unwrap_or(1);
    let key_cap = (width / 3).max(1).min(width.saturating_sub(gap_width + 2));
    let key_width = longest.min(key_cap);
    let value_width = width.saturating_sub(key_width + gap_width);
    let mut scratch = String::new();
    for row in batch.rows() {
        for c in 0..ncols {
            let paint = look.paint(&row, c);
            let name = look.header(columns, c);
            for (n, line) in wrap(look.cell(&row, c, &mut scratch), value_width)
                .iter()
                .enumerate()
            {
                if n == 0 {
                    write_text(w, name, key_width, look.color, true);
                } else {
                    write_spaces(w, key_width);
                }
                let _ = w.write_all(look.style.gap.as_bytes());
                if let Some(ansi) = paint {
                    let _ = w.write_all(ansi);
                    let _ = w.write_all(line.as_bytes());
                    let _ = w.write_all(COLOR_RESET);
                } else {
                    let _ = w.write_all(line.as_bytes());
                }
                let _ = w.write_all(b"\n");
            }
        }
    }
}

pub fn plain_cell<'s>(cell: Datum<'s>, scratch: &'s mut String) -> &'s str {
    cell.text(scratch)
}

fn is_ls_batch(batch: &RecordBatch) -> bool {
    batch.schema().names().eq(LS_SCHEMA)
}

fn format_human_size(bytes: u64, out: &mut String) {
    use std::fmt::Write as _;
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        let _ = write!(out, "{bytes}B");
        return;
    }
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    let prec = usize::from(value < 10.0);
    let _ = write!(out, "{value:.prec$}{}", UNITS[unit]);
}

#[cfg(test)]
#[path = "../../tests/unit/value/fit.rs"]
mod tests;
