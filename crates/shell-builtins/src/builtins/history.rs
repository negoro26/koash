use shell_core::value::{Code, Record, Rows, UnixTime, Value, record};
use shell_core::{History, Session};

use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

record! {
    struct HistoryRow<'a> {
        n: u64,
        time: UnixTime,
        cwd: &'a str,
        exit: u64,
        #[text] command: &'a str,
    }
}

static SIGNATURE: Signature = Signature {
    name: "history",
    description: "List the interactive command history, optionally only the last N entries",
    columns: <HistoryRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

simple!(HistoryList, &SIGNATURE, run_history_list);

fn run_history_list(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let shown = match args.operands.as_slice() {
        [] => None,
        [count] => match count.parse::<usize>() {
            Ok(count) => Some(count),
            Err(_) => {
                fail(
                    session,
                    Code::History,
                    format!("history: {count}: numeric argument required"),
                );
                return Ok(Value::Empty);
            }
        },
        _ => {
            fail(session, Code::History, "history: too many arguments".into());
            return Ok(Value::Empty);
        }
    };
    let history = History::load_default();
    let entries = history.entries();
    let skip = shown.map_or(0, |count| entries.len().saturating_sub(count));
    let mut rows = Rows::of::<HistoryRow>(entries.len() - skip);
    for (index, entry) in entries.iter().enumerate().skip(skip) {
        rows.push(&HistoryRow {
            n: index as u64 + 1,
            time: UnixTime(entry.timestamp),
            cwd: &entry.cwd,
            exit: u64::from(entry.exit_code.unsigned_abs() & 0xff),
            command: &entry.command,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
