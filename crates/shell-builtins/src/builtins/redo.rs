use shell_core::Session;
use shell_core::value::{Record, Value};

use super::undo::{TxRow, ledger_step};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "redo",
    description: "Re-apply the transactional micro-commit most recently undone",
    flags: &[Flag::switch(
        'f',
        "force",
        "redo over changes made since the undo, losing what cannot be kept",
    )],
    columns: <TxRow<'static> as Record>::COLUMNS,
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

builtin!(Redo, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let force = Args::parse(&SIGNATURE, args)?.has("force");
    ledger_step(session, &SIGNATURE, args, |s| s.redo_last(force))
}
