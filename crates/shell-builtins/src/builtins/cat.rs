use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::{
    HASHLINE_COLUMNS, HashlineRows, operands_read_stdin, push_hashline_rows, resolve_path,
    text_lines, usage_error,
};
use super::fs_ops::{describe, fail};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Cat;

static SIGNATURE: Signature = Signature {
    name: "cat",
    aliases: &[],
    description: "Read file contents with Hashline anchors or raw bytes",
    flags: &[
        Flag::switch(
            'r',
            "raw",
            "write the bytes unchanged instead of Hashline rows",
        ),
        Flag::switch(
            'n',
            "number",
            "number the lines of raw output (Hashline rows always carry line numbers)",
        ),
        Flag::valued(
            'L',
            "lines",
            "emit only lines in 1-based inclusive range START:END",
        ),
    ],
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

fn parse_line_range(spec: &str) -> Result<(u64, u64), StructuredDiagnostic> {
    let invalid = || {
        usage_error(
            format!("cat: invalid line range '{spec}'"),
            "cat [-r] [-n] [-L START:END] [FILE]...",
        )
    };
    let s = spec.trim();
    if s.is_empty() {
        return Err(invalid());
    }
    let split = s
        .split_once(':')
        .or_else(|| s.split_once(".."))
        .or_else(|| s.split_once(','));
    let (start, end) = match split {
        Some((a, b)) => {
            let start = if a.trim().is_empty() {
                1
            } else {
                a.trim().parse::<u64>().map_err(|_| invalid())?
            };
            let end = if b.trim().is_empty() {
                u64::MAX
            } else {
                b.trim().parse::<u64>().map_err(|_| invalid())?
            };
            (start, end)
        }
        None => {
            let n = s.parse::<u64>().map_err(|_| invalid())?;
            (n, n)
        }
    };
    if start == 0 || start > end {
        return Err(invalid());
    }
    Ok((start, end))
}

impl Builtin for Cat {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn reads_input(&self, args: &[String]) -> bool {
        operands_read_stdin(&SIGNATURE, args)
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let args = Args::parse(&SIGNATURE, args)?;
        let raw = args.has("raw");
        let number = args.has("number") && raw;
        let range = match args.value("lines") {
            Some(spec) => Some(parse_line_range(spec)?),
            None => None,
        };
        if args.operands.is_empty() && !number && range.is_none() {
            return Ok(input);
        }
        let operands: &[&str] = if args.operands.is_empty() {
            &["-"]
        } else {
            &args.operands
        };

        let mut stdin = Some(input);
        let mut out = Vec::new();
        let mut rows = HashlineRows::new();
        let mut numbered = 0u64;
        for operand in operands {
            let (label, bytes) = if *operand == "-" {
                let bytes = stdin.take().map(Value::into_raw_bytes).unwrap_or_default();
                ("<stdin>", bytes)
            } else {
                let path = resolve_path(session, operand);
                match std::fs::read(&path) {
                    Ok(bytes) => {
                        session.record_read(&path);
                        (*operand, bytes)
                    }
                    Err(e) => {
                        fail(
                            session,
                            "E_CAT",
                            format!("cat: {operand}: {}", describe(&e)),
                        );
                        continue;
                    }
                }
            };
            if !raw {
                match range {
                    Some((start, end)) => {
                        let skip = (start - 1) as usize;
                        let take = end
                            .saturating_sub(start)
                            .saturating_add(1)
                            .min(usize::MAX as u64) as usize;
                        push_hashline_rows(
                            &mut rows,
                            label,
                            start,
                            text_lines(&bytes).skip(skip).take(take),
                        );
                    }
                    None => push_hashline_rows(&mut rows, label, 1, text_lines(&bytes)),
                }
            } else if let Some((start, end)) = range {
                for (idx, line) in bytes.split_inclusive(|b| *b == b'\n').enumerate() {
                    let ln = (idx as u64) + 1;
                    if ln < start {
                        continue;
                    }
                    if ln > end {
                        break;
                    }
                    if number {
                        out.extend_from_slice(format!("{ln:>6}\t").as_bytes());
                    }
                    out.extend_from_slice(line);
                }
            } else if number {
                for line in bytes.split_inclusive(|b| *b == b'\n') {
                    numbered += 1;
                    out.extend_from_slice(format!("{numbered:>6}\t").as_bytes());
                    out.extend_from_slice(line);
                }
            } else {
                out.extend_from_slice(&bytes);
            }
        }
        Ok(if raw {
            Value::from_bytes(out)
        } else {
            Value::from_batch(rows.finish()?)
        })
    }
}
