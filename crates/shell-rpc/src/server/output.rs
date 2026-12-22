use std::sync::mpsc::Receiver;

use shell_core::Chunk;
use shell_core::value::{
    RecordBatch, Records, Redactor, Status, StructuredDiagnostic, Value, batch_to_compact_sigil,
};

use super::{CAPTURE_MAX, Call, Payload, fire_rule, write_spill_file};
use crate::protocol::{ExecParams, OutputFormat};

#[derive(Default)]
struct Captured {
    bytes: Vec<u8>,
    clipped: bool,
}

impl Captured {
    fn push(&mut self, bytes: &[u8]) {
        let room = CAPTURE_MAX.saturating_sub(self.bytes.len());
        self.bytes
            .extend_from_slice(&bytes[..bytes.len().min(room)]);
        self.clipped |= bytes.len() > room;
    }

    fn redact(&mut self, redactor: &Redactor) {
        if !redactor.is_empty() {
            self.bytes = redactor.bytes(std::mem::take(&mut self.bytes));
        }
        if self.clipped {
            let kept = self.bytes.len().saturating_sub(redactor.overhang());
            self.bytes.truncate(kept);
            self.bytes
                .extend_from_slice(shell_core::state::spill::TRUNCATED.as_bytes());
        }
    }
}

#[derive(Default)]
pub(super) struct RunOutput {
    batches: Vec<RecordBatch>,
    stdout: Captured,
    stderr: Captured,
}

impl RunOutput {
    fn redact(&mut self, redactor: &Redactor) {
        if !redactor.is_empty() {
            self.batches.iter_mut().for_each(|b| b.redact(redactor));
        }
        self.stdout.redact(redactor);
        self.stderr.redact(redactor);
    }
}

pub(super) struct OutputSummary {
    pub(super) exit_code: Status,
    pub(super) truncated: bool,
    pub(super) spill_uri: Option<String>,
}

impl OutputSummary {
    fn spill(&mut self, write: impl FnOnce() -> Option<String>) {
        self.truncated = true;
        if self.spill_uri.is_none() {
            self.spill_uri = write();
        }
    }
}

struct Budget {
    max: usize,
    used: usize,
    kept: usize,
    spilled: bool,
    buf: String,
    full: bool,
}

impl Budget {
    fn new(max: usize) -> Self {
        Self {
            max,
            used: 0,
            kept: 0,
            spilled: false,
            buf: String::new(),
            full: false,
        }
    }

    fn admit(&mut self, line: &str) {
        let len = line.len() + 1;
        if !self.spilled && self.used.saturating_add(len) > self.max {
            self.spilled = true;
        }
        if !self.spilled {
            self.used = self.used.saturating_add(len);
            self.kept += 1;
        }
        if self.max == usize::MAX || self.full {
            return;
        }
        if self.buf.len() + len > CAPTURE_MAX {
            self.full = true;
            self.buf.push_str(shell_core::state::spill::TRUNCATED);
            return;
        }
        self.buf.push_str(line);
        self.buf.push('\n');
    }
}

pub(super) fn collect_chunks(rx: Receiver<Chunk>) -> RunOutput {
    let mut out = RunOutput::default();
    for chunk in rx {
        match chunk {
            Chunk::Stdout(bytes) => out.stdout.push(&bytes),
            Chunk::Stderr(bytes) => out.stderr.push(&bytes),
            Chunk::Batch(batch) => out.batches.push(batch),
            Chunk::Diag(diag) => out.stderr.push(format!("{diag}\n").as_bytes()),
        }
    }
    out
}

pub(super) fn send_output(
    call: Call,
    params: &ExecParams,
    mut out: RunOutput,
    redactor: &Redactor,
    exit_code: Status,
) -> Result<OutputSummary, StructuredDiagnostic> {
    out.redact(redactor);
    let mut summary = OutputSummary {
        exit_code,
        truncated: out.stdout.clipped || out.stderr.clipped,
        spill_uri: None,
    };
    let max = params.max_output_bytes.unwrap_or(usize::MAX);
    send_records(call, params, &out.batches, max, redactor, &mut summary)?;
    // Chunks are merged per kind, so notices like "running the real ls" must be sent before the output they announce.
    if !out.stderr.bytes.is_empty() {
        let text = String::from_utf8_lossy(&out.stderr.bytes).into_owned();
        call.send(&call.chunk(Payload::Stderr(text)))?;
    }
    send_stdout(call, params, &out.stdout.bytes, max, &mut summary)?;
    Ok(summary)
}

fn send_records(
    call: Call,
    params: &ExecParams,
    batches: &[RecordBatch],
    max: usize,
    redactor: &Redactor,
    summary: &mut OutputSummary,
) -> Result<(), StructuredDiagnostic> {
    let records = Records::of(batches);
    if records.is_empty() {
        return Ok(());
    }
    let mut budget = Budget::new(max);
    for line in records.json_lines() {
        if fire_rule(call, &params.stream_rules, &line)? {
            summary.exit_code = Status::FAILURE;
            break;
        }
        budget.admit(&line);
    }
    let kept = budget.kept;
    if budget.spilled {
        summary.spill(|| write_spill_file(budget.buf.as_bytes(), "ndjson"));
    }
    if kept == 0 {
        return Ok(());
    }
    let payload = match params.format {
        OutputFormat::Compact => {
            let sigil = batch_to_compact_sigil(&RecordBatch::merged(batches, kept));
            Payload::Compact(redactor.joined_rows(sigil))
        }
        OutputFormat::Text => {
            let mut text = Vec::new();
            let mut left = kept;
            for batch in batches {
                if left == 0 {
                    break;
                }
                let mut batch = batch.clone();
                batch.truncate_rows(left);
                left -= batch.nrows();
                Value::from_batch(batch).render_tty(&mut text, false, None);
            }
            Payload::Stdout(redactor.joined_rows(String::from_utf8_lossy(&text).into_owned()))
        }
        OutputFormat::Json => Payload::Records(records.take(kept)),
    };
    call.send(&call.chunk(payload))
}

fn send_stdout(
    call: Call,
    params: &ExecParams,
    bytes: &[u8],
    max: usize,
    summary: &mut OutputSummary,
) -> Result<(), StructuredDiagnostic> {
    if bytes.is_empty() {
        return Ok(());
    }
    for line in String::from_utf8_lossy(bytes).lines() {
        if fire_rule(call, &params.stream_rules, line)? {
            summary.exit_code = Status::FAILURE;
            return Ok(());
        }
    }
    let kept = if bytes.len() > max {
        summary.spill(|| write_spill_file(bytes, "log"));
        &bytes[..max]
    } else {
        bytes
    };
    if kept.is_empty() {
        return Ok(());
    }
    call.send(&call.chunk(Payload::Stdout(String::from_utf8_lossy(kept).into_owned())))
}

#[cfg(test)]
#[path = "../../tests/unit/server/output.rs"]
mod tests;
