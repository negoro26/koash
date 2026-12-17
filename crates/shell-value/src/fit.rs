use std::borrow::Cow;
use std::io::{BufWriter, Write};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{Column, Datum, RecordBatch, Rows, Schema};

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

#[derive(Clone, Copy)]
struct Look<'a> {
    color: bool,
    style: &'a TableStyle,
    text: CellText,
    ls_paints: Option<&'a [Option<&'static [u8]>]>,
}

impl Look<'_> {
    fn right_aligned(&self, col: usize) -> bool {
        self.ls_paints.is_some() && col == LS_SIZE
    }

    fn paint(&self, col: usize, row: usize) -> Option<&'static [u8]> {
        self.ls_paints
            .filter(|_| col == LS_NAME)
            .and_then(|paints| paints[row])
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
        ls_paints: None,
    };
    if style.plain && is_ls_batch(batch) {
        let (view, paints) = ls_view(batch, color);
        let look = Look {
            text: plain_cell,
            ls_paints: Some(&paints),
            ..look
        };
        render_table(&view, writer, width, &look);
    } else {
        render_table(batch, writer, width, &look);
    }
}

fn render_table(batch: &RecordBatch, writer: &mut dyn Write, width: usize, look: &Look<'_>) {
    let ncols = batch.ncols();
    if ncols == 0 || batch.nrows() == 0 {
        return;
    }
    let width = width.max(1);
    let gap_width = look.style.gap.width();
    let columns = batch.schema().columns();

    let mut natural: Vec<usize> = columns.iter().map(|c| clean(c.name()).width()).collect();
    let mut scratch = String::new();
    for row in batch.rows() {
        for (c, cell) in row.iter().enumerate() {
            natural[c] = natural[c].max(clean((look.text)(cell, &mut scratch)).width());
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
        let shown = if look.ls_paints.is_some() {
            match max_cols {
                1 => vec![LS_NAME],
                2 => vec![LS_SIZE, LS_NAME],
                3 => vec![0, LS_SIZE, LS_NAME],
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
        let name = columns[c].name();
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
    for (r, row) in batch.rows().enumerate() {
        for (i, &c) in shown.iter().enumerate() {
            if i > 0 {
                let _ = w.write_all(look.style.gap.as_bytes());
            }
            let cell = (look.text)(row.get(c), &mut scratch);
            let decor = (look.right_aligned(c), look.paint(c, r), i != last);
            write_cell(w, cell, widths[i], decor);
        }
        let _ = w.write_all(b"\n");
    }
}

fn write_record<W: Write>(w: &mut W, batch: &RecordBatch, width: usize, look: &Look<'_>) {
    let columns = batch.schema().columns();
    let gap_width = look.style.gap.width();
    let longest = columns
        .iter()
        .map(|c| clean(c.name()).width())
        .max()
        .unwrap_or(1);
    let key_cap = (width / 3).max(1).min(width.saturating_sub(gap_width + 2));
    let key_width = longest.min(key_cap);
    let value_width = width.saturating_sub(key_width + gap_width);
    let mut scratch = String::new();
    for (r, row) in batch.rows().enumerate() {
        for (c, column) in columns.iter().enumerate() {
            let paint = look.paint(c, r);
            for (n, line) in wrap((look.text)(row.get(c), &mut scratch), value_width)
                .iter()
                .enumerate()
            {
                if n == 0 {
                    write_text(w, column.name(), key_width, look.color, true);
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

const LS_SCHEMA: [&str; 6] = ["ext", "kind", "modified", "name", "permissions", "size"];
const LS_SIZE: usize = 2;
const LS_NAME: usize = 3;

fn is_ls_batch(batch: &RecordBatch) -> bool {
    batch.schema().names().eq(LS_SCHEMA)
}

fn human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let (mut value, mut unit) = (bytes as f64, 0);
    while value >= 1024.0 && unit + 1 < UNITS.len() {
        value /= 1024.0;
        unit += 1;
    }
    if value >= 10.0 {
        format!("{value:.0}{}", UNITS[unit])
    } else {
        format!("{value:.1}{}", UNITS[unit])
    }
}

fn ls_view(batch: &RecordBatch, color: bool) -> (RecordBatch, Vec<Option<&'static [u8]>>) {
    let schema = ["mode", "modified", "size", "name"].map(Column::new);
    let mut rows = Rows::new(Schema::from(schema.to_vec()));
    let mut paints = Vec::with_capacity(batch.nrows());
    for row in batch.rows() {
        let kind = row.get(1).as_str().unwrap_or("file");
        let name = row.get(3).as_str().unwrap_or("");
        let (mode, bits) = match row.get(4) {
            Datum::Mode(m) => (m.unix_mode(kind).as_str().to_string(), m.0),
            _ => ("----------".to_string(), 0),
        };
        let modified = match row.get(2) {
            Datum::Time(t) => t.human_datetime().as_str().to_string(),
            _ => String::new(),
        };
        let size = match row.get(5) {
            Datum::UInt(n) if kind != "dir" => human_size(n),
            Datum::Int(n) if kind != "dir" => human_size(n.max(0) as u64),
            _ => String::new(),
        };
        let shown = if kind == "dir" && !name.ends_with('/') {
            format!("{name}/")
        } else {
            name.to_string()
        };
        let base = name.rsplit('/').next().unwrap_or(name);
        paints.push(if !color {
            None
        } else if kind == "dir" {
            Some(COLOR_DIR)
        } else if kind == "symlink" {
            Some(COLOR_LINK)
        } else if bits & 0o111 != 0 {
            Some(COLOR_EXEC)
        } else if base.starts_with('.') {
            Some(COLOR_DOT)
        } else {
            None
        });
        rows.push_with(|sink| {
            for cell in [&mode, &modified, &size, &shown] {
                sink.put(Datum::Str(cell));
            }
        });
    }
    (rows.finish(), paints)
}
