use std::borrow::Cow;
use std::io::{BufWriter, Write};

use unicode_width::{UnicodeWidthChar, UnicodeWidthStr};

use crate::{Datum, RecordBatch};

pub type CellText = for<'s> fn(Datum<'s>, &'s mut String) -> &'s str;

const ELLIPSIS: &str = "…";
const COLOR_HEADER: &[u8] = b"\x1b[1;36m";
const COLOR_DIR: &[u8] = b"\x1b[1;94m";
const COLOR_EXEC: &[u8] = b"\x1b[1;32m";
const COLOR_LINK: &[u8] = b"\x1b[35m";
const COLOR_DOT: &[u8] = b"\x1b[2m";
const COLOR_RESET: &[u8] = b"\x1b[0m";

const LS_SCHEMA: [&str; 6] = ["ext", "kind", "modified", "name", "permissions", "size"];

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
    while end > 0 && text[..end].width() > budget {
        end -= text[..end].chars().next_back().map_or(1, char::len_utf8);
    }
    end
}

fn write_spaces<W: Write>(w: &mut W, count: usize) {
    const SPACES: &str = "                                                                ";
    let mut left = count;
    while left > 0 {
        let n = left.min(SPACES.len());
        let _ = w.write_all(&SPACES.as_bytes()[..n]);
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

fn write_cell<W: Write>(w: &mut W, text: &str, width: usize, pad: bool) {
    let written = write_clipped(w, text, width);
    if pad {
        write_spaces(w, width.saturating_sub(written));
    }
}

fn write_header<W: Write>(w: &mut W, name: &str, width: usize, color: bool, pad: bool) {
    if color {
        let _ = w.write_all(COLOR_HEADER);
    }
    let written = write_clipped(w, name, width);
    if color {
        let _ = w.write_all(COLOR_RESET);
    }
    if pad {
        write_spaces(w, width.saturating_sub(written));
    }
}

fn shrink(natural: &[usize], avail: usize) -> Vec<usize> {
    let sum: usize = natural.iter().sum();
    if sum <= avail {
        return natural.to_vec();
    }
    let mut cap = natural.iter().copied().max().unwrap_or(1);
    while cap > 1 && natural.iter().map(|&w| w.min(cap)).sum::<usize>() > avail {
        cap -= 1;
    }
    let mut slack = avail.saturating_sub(natural.iter().map(|&w| w.min(cap)).sum());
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

pub fn render_fitted(
    batch: &RecordBatch,
    writer: &mut dyn Write,
    color: bool,
    width: usize,
    style: &TableStyle,
    text: CellText,
) {
    let ncols = batch.ncols();
    if ncols == 0 || batch.nrows() == 0 {
        return;
    }
    if style.plain && is_ls_batch(batch) {
        render_ls_view(batch, writer, color, width, style);
        return;
    }
    let width = width.max(1);
    let gap_width = style.gap.width();
    let columns = batch.schema().columns();

    let mut natural: Vec<usize> = columns.iter().map(|c| clean(c.name()).width()).collect();
    let mut scratch = String::new();
    for row in batch.rows() {
        for (c, cell) in row.iter().enumerate() {
            natural[c] = natural[c].max(clean(text(cell, &mut scratch)).width());
        }
    }

    let mut bw = BufWriter::with_capacity(8192, writer);
    let total = natural.iter().sum::<usize>() + gap_width * (ncols - 1);
    if total <= width {
        write_grid(
            &mut bw,
            batch,
            &(0..ncols).collect::<Vec<_>>(),
            &natural,
            color,
            style,
            text,
        );
    } else if batch.nrows() == 1 && ncols > 1 && width >= gap_width + 3 {
        write_record(&mut bw, batch, color, width, style, text);
    } else {
        let mut shown: Vec<usize> = (0..ncols).collect();
        if shown.iter().any(|&c| columns[c].is_detail())
            && shown.iter().any(|&c| !columns[c].is_detail())
        {
            shown.retain(|&c| !columns[c].is_detail());
        }
        shown.truncate(((width + gap_width) / (1 + gap_width)).max(1));
        let avail = width.saturating_sub(gap_width * (shown.len() - 1));
        let widths = shrink(
            &shown.iter().map(|&c| natural[c]).collect::<Vec<_>>(),
            avail,
        );
        let mut full = vec![0; ncols];
        for (&c, &w) in shown.iter().zip(&widths) {
            full[c] = w;
        }
        write_grid(&mut bw, batch, &shown, &full, color, style, text);
    }
    let _ = bw.flush();
}

fn write_grid<W: Write>(
    w: &mut W,
    batch: &RecordBatch,
    shown: &[usize],
    widths: &[usize],
    color: bool,
    style: &TableStyle,
    text: CellText,
) {
    let columns = batch.schema().columns();
    let last = shown.last().copied();
    for &c in shown {
        if c != shown[0] {
            let _ = w.write_all(style.gap.as_bytes());
        }
        write_header(w, columns[c].name(), widths[c], color, Some(c) != last);
    }
    let _ = w.write_all(b"\n");
    for &c in shown {
        if c != shown[0] {
            let _ = w.write_all(style.rule_gap.as_bytes());
        }
        write_rule(w, style.rule, widths[c]);
    }
    let _ = w.write_all(b"\n");
    let mut scratch = String::new();
    for row in batch.rows() {
        for &c in shown {
            if c != shown[0] {
                let _ = w.write_all(style.gap.as_bytes());
            }
            write_cell(
                w,
                text(row.get(c), &mut scratch),
                widths[c],
                Some(c) != last,
            );
        }
        let _ = w.write_all(b"\n");
    }
}

fn write_record<W: Write>(
    w: &mut W,
    batch: &RecordBatch,
    color: bool,
    width: usize,
    style: &TableStyle,
    text: CellText,
) {
    let columns = batch.schema().columns();
    let gap_width = style.gap.width();
    let key_width = columns
        .iter()
        .map(|c| clean(c.name()).width())
        .max()
        .unwrap_or(1)
        .min((width / 3).max(1))
        .min(width.saturating_sub(gap_width + 2));
    let value_width = width.saturating_sub(key_width + gap_width);
    let mut scratch = String::new();
    for row in batch.rows() {
        for (c, column) in columns.iter().enumerate() {
            for (n, line) in wrap(text(row.get(c), &mut scratch), value_width)
                .iter()
                .enumerate()
            {
                if n == 0 {
                    write_header(w, column.name(), key_width, color, true);
                } else {
                    write_spaces(w, key_width);
                }
                let _ = w.write_all(style.gap.as_bytes());
                let _ = w.write_all(line.as_bytes());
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

fn format_human_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "K", "M", "G", "T"];
    if bytes < 1024 {
        return format!("{bytes}B");
    }
    let mut val = bytes as f64;
    let mut idx = 0usize;
    while val >= 1024.0 && idx + 1 < UNITS.len() {
        val /= 1024.0;
        idx += 1;
    }
    if val >= 10.0 {
        format!("{val:.0}{}", UNITS[idx])
    } else {
        format!("{val:.1}{}", UNITS[idx])
    }
}

struct LsDisplayRow {
    mode: String,
    modified: String,
    size: String,
    name: String,
    name_color: Option<&'static [u8]>,
}

fn render_ls_view(
    batch: &RecordBatch,
    writer: &mut dyn Write,
    color: bool,
    width: usize,
    style: &TableStyle,
) {
    let width = width.max(1);
    let gap_width = style.gap.width();
    let headers = ["mode", "modified", "size", "name"];
    let mut rows = Vec::with_capacity(batch.nrows());
    let mut natural = [
        headers[0].len(),
        headers[1].len(),
        headers[2].len(),
        headers[3].len(),
    ];
    for row in batch.rows() {
        let kind = row.get(1).as_str().unwrap_or("file");
        let modified = match row.get(2) {
            Datum::Time(t) => t.human_datetime().as_str().to_string(),
            _ => String::new(),
        };
        let raw_name = row.get(3).as_str().unwrap_or("");
        let (mode, mode_bits) = match row.get(4) {
            Datum::Mode(m) => (m.unix_mode(kind).as_str().to_string(), m.0),
            _ => ("----------".to_string(), 0),
        };
        let size = if kind == "dir" {
            String::new()
        } else {
            match row.get(5) {
                Datum::UInt(n) => format_human_size(n),
                Datum::Int(n) => format_human_size(n.max(0) as u64),
                _ => String::new(),
            }
        };
        let name = if kind == "dir" && !raw_name.ends_with('/') {
            format!("{raw_name}/")
        } else {
            raw_name.to_string()
        };
        let base = raw_name.rsplit('/').next().unwrap_or(raw_name);
        let name_color = if !color {
            None
        } else if kind == "dir" {
            Some(COLOR_DIR)
        } else if kind == "symlink" {
            Some(COLOR_LINK)
        } else if mode_bits & 0o111 != 0 {
            Some(COLOR_EXEC)
        } else if base.starts_with('.') {
            Some(COLOR_DOT)
        } else {
            None
        };
        natural[0] = natural[0].max(clean(&mode).width());
        natural[1] = natural[1].max(clean(&modified).width());
        natural[2] = natural[2].max(clean(&size).width());
        natural[3] = natural[3].max(clean(&name).width());
        rows.push(LsDisplayRow {
            mode,
            modified,
            size,
            name,
            name_color,
        });
    }

    let mut bw = BufWriter::with_capacity(8192, writer);
    let total = natural.iter().sum::<usize>() + gap_width * 3;
    let (shown, widths): (Vec<usize>, Vec<usize>) = if total <= width {
        (vec![0, 1, 2, 3], natural.to_vec())
    } else if rows.len() == 1 && width >= gap_width + 3 {
        let key_width = headers
            .iter()
            .map(|h| h.len())
            .max()
            .unwrap_or(1)
            .min((width / 3).max(1))
            .min(width.saturating_sub(gap_width + 2));
        let value_width = width.saturating_sub(key_width + gap_width);
        let r = &rows[0];
        let vals = [&r.mode, &r.modified, &r.size, &r.name];
        for (i, &h) in headers.iter().enumerate() {
            for (n, line) in wrap(vals[i], value_width).iter().enumerate() {
                if n == 0 {
                    write_header(&mut bw, h, key_width, color, true);
                } else {
                    write_spaces(&mut bw, key_width);
                }
                let _ = bw.write_all(style.gap.as_bytes());
                if i == 3
                    && let Some(ansi) = r.name_color
                {
                    let _ = bw.write_all(ansi);
                    let _ = bw.write_all(line.as_bytes());
                    let _ = bw.write_all(COLOR_RESET);
                } else {
                    let _ = bw.write_all(line.as_bytes());
                }
                let _ = bw.write_all(b"\n");
            }
        }
        let _ = bw.flush();
        return;
    } else {
        let max_cols = ((width + gap_width) / (1 + gap_width)).clamp(1, 4);
        let shown: Vec<usize> = match max_cols {
            1 => vec![3],
            2 => vec![2, 3],
            3 => vec![0, 2, 3],
            _ => vec![0, 1, 2, 3],
        };
        let avail = width.saturating_sub(gap_width * (shown.len() - 1));
        let shrunk = shrink(
            &shown.iter().map(|&c| natural[c]).collect::<Vec<_>>(),
            avail,
        );
        let mut full = vec![0; 4];
        for (&c, &w) in shown.iter().zip(&shrunk) {
            full[c] = w;
        }
        (shown, full)
    };

    let last = shown.last().copied();
    for &c in &shown {
        if c != shown[0] {
            let _ = bw.write_all(style.gap.as_bytes());
        }
        if c == 2 && Some(c) != last {
            let w = headers[c].len();
            write_spaces(&mut bw, widths[c].saturating_sub(w));
            write_header(&mut bw, headers[c], widths[c].min(w), color, false);
        } else {
            write_header(&mut bw, headers[c], widths[c], color, Some(c) != last);
        }
    }
    let _ = bw.write_all(b"\n");
    for &c in &shown {
        if c != shown[0] {
            let _ = bw.write_all(style.rule_gap.as_bytes());
        }
        write_rule(&mut bw, style.rule, widths[c]);
    }
    let _ = bw.write_all(b"\n");
    for r in &rows {
        let vals = [&r.mode, &r.modified, &r.size, &r.name];
        for &c in &shown {
            if c != shown[0] {
                let _ = bw.write_all(style.gap.as_bytes());
            }
            if c == 2 {
                let text = clean(vals[c]);
                let w = text.width();
                if w <= widths[c] {
                    write_spaces(&mut bw, widths[c] - w);
                    let _ = bw.write_all(text.as_bytes());
                } else {
                    write_cell(&mut bw, vals[c], widths[c], false);
                }
            } else if c == 3 {
                if let Some(ansi) = r.name_color {
                    let _ = bw.write_all(ansi);
                    let written = write_clipped(&mut bw, vals[c], widths[c]);
                    let _ = bw.write_all(COLOR_RESET);
                    if Some(c) != last {
                        write_spaces(&mut bw, widths[c].saturating_sub(written));
                    }
                } else {
                    write_cell(&mut bw, vals[c], widths[c], Some(c) != last);
                }
            } else {
                write_cell(&mut bw, vals[c], widths[c], Some(c) != last);
            }
        }
        let _ = bw.write_all(b"\n");
    }
    let _ = bw.flush();
}
