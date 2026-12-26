use std::io::{IsTerminal, Write};
use std::os::fd::AsRawFd;

use serde::Serialize;
use shell_core::exec::Terminal;
use shell_core::value::{Datum, RecordBatch, Records, TableStyle, Value, render_fitted};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SurfaceMode {
    AnsiTty,
    Plain,
    TernSurfaceProtocol,
}

impl SurfaceMode {
    pub fn detect(force_tsp: bool) -> Self {
        let color = std::io::stdout().is_terminal() && std::env::var_os("NO_COLOR").is_none();
        if force_tsp || std::env::var("TERM_PROGRAM").as_deref() == Ok("Tern") {
            Self::TernSurfaceProtocol
        } else if color {
            Self::AnsiTty
        } else {
            Self::Plain
        }
    }
}

#[derive(Serialize)]
struct TspTableFrame<'a> {
    tsp: &'static str,
    kind: &'static str,
    columns: &'a [String],
    rows: Records<'a>,
}

#[derive(Serialize)]
struct TspTextFrame<'a> {
    tsp: &'static str,
    kind: &'static str,
    content: &'a str,
}

const FALLBACK_COLUMNS: usize = 80;

fn stdout_columns() -> Option<usize> {
    let mut size = nix::libc::winsize {
        ws_row: 0,
        ws_col: 0,
        ws_xpixel: 0,
        ws_ypixel: 0,
    };
    let fd = std::io::stdout().as_raw_fd();
    // SAFETY: TIOCGWINSZ writes one `winsize` through the pointer, and `size` is a live, exclusively
    // borrowed one. A closed or non-terminal stdout only makes the call fail.
    let rc = unsafe { nix::libc::ioctl(fd, nix::libc::TIOCGWINSZ, &mut size) };
    (rc == 0 && size.ws_col > 0).then_some(usize::from(size.ws_col))
}

pub fn terminal_width(columns: Option<&str>) -> Option<usize> {
    if !std::io::stdout().is_terminal() {
        return None;
    }
    let from_env = columns
        .and_then(|v| v.trim().parse::<usize>().ok())
        .filter(|&w| w > 0);
    Some(from_env.or_else(stdout_columns).unwrap_or(FALLBACK_COLUMNS))
}

pub fn terminal(mode: SurfaceMode) -> Terminal {
    match mode {
        SurfaceMode::AnsiTty => Terminal::new(render_ansi, false, &[]),
        SurfaceMode::Plain => Terminal::new(render_plain, false, &[]),
        SurfaceMode::TernSurfaceProtocol => Terminal::new(render_tsp_terminal, true, &["--tsp"]),
    }
}

fn render_ansi(val: Value, writer: &mut dyn Write, columns: Option<&str>) {
    val.render_tty(writer, true, terminal_width(columns));
}

fn render_plain(val: Value, writer: &mut dyn Write, columns: Option<&str>) {
    val.render_tty(writer, false, terminal_width(columns));
}

fn render_tsp_terminal(val: Value, writer: &mut dyn Write, columns: Option<&str>) {
    render_tsp(val, writer, terminal_width(columns));
}

fn render_tsp(val: Value, writer: &mut dyn Write, width: Option<usize>) {
    match val {
        Value::Empty => {}
        Value::Batch(batch) => {
            if batch.is_empty() {
                return;
            }
            let columns: Vec<String> = batch.schema().names().map(str::to_string).collect();
            let frame = TspTableFrame {
                tsp: "1.0",
                kind: "table",
                columns: &columns,
                rows: batch.records(),
            };
            if let Ok(json) = serde_json::to_string(&frame) {
                let _ = write!(writer, "\x1b]9001;{json}\x07");
                let preview = fitted_preview(&batch, width.unwrap_or(usize::MAX));
                let _ = writeln!(writer, "{preview}");
                let _ = writer.flush();
            }
        }
        Value::Bytes(buf) => {
            let text = String::from_utf8_lossy(&buf);
            let frame = TspTextFrame {
                tsp: "1.0",
                kind: "text",
                content: &text,
            };
            if let Ok(json) = serde_json::to_string(&frame) {
                let _ = write!(writer, "\x1b]9001;{json}\x07");
            }
            let _ = writer.write_all(&buf);
            let _ = writer.flush();
        }
    }
}

fn fitted_preview(batch: &RecordBatch, width: usize) -> String {
    let mut out = Vec::new();
    render_fitted(
        batch,
        &mut out,
        false,
        width,
        &TableStyle::BOX,
        preview_cell,
    );
    String::from_utf8_lossy(&out)
        .trim_end_matches('\n')
        .to_string()
}

fn preview_cell<'s>(cell: Datum<'s>, scratch: &'s mut String) -> &'s str {
    *scratch = preview_text(cell);
    scratch
}

fn preview_text(cell: Datum<'_>) -> String {
    match cell {
        Datum::Null => String::new(),
        Datum::Float(f) if !f.is_finite() => String::new(),
        Datum::Str(s) => s.to_string(),
        Datum::Time(time) => time.to_string(),
        Datum::Mode(mode) => mode.to_string(),
        other => serde_json::to_string(&other).unwrap_or_default(),
    }
}
