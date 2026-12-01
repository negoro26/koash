use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use super::common::{WhatIfRow, WhatIfRows};
use super::fs_ops::{MoveOpts, move_operand, plan_transfers};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Mv;

static SIGNATURE: Signature = Signature {
    name: "mv",
    aliases: &[],
    description: "Move or rename files",
    flags: &[
        Flag::switch('n', "no-clobber", "never replace an existing file"),
        Flag::switch(
            'f',
            "force",
            "replace existing files without asking (the default)",
        ),
        Flag::switch('v', "verbose", "say what was moved"),
        Flag::long_switch("what-if", "preview moves without modifying disk"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

impl Builtin for Mv {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let args = Args::parse(&SIGNATURE, args)?;
        let transfers = plan_transfers(session, "mv", "E_MV", &args.operands)?;
        if args.has("what-if") {
            let mut rows = WhatIfRows::new();
            for t in &transfers {
                let detail = format!("from {}", t.src_label);
                rows.push(&WhatIfRow {
                    action: "move",
                    path: &t.dest_label,
                    detail: &detail,
                });
            }
            return Ok(Value::from_batch(rows.finish_or_empty()?));
        }
        let opts = MoveOpts {
            no_clobber: args.last_of(&["n", "f"]) == Some("n"),
            verbose: args.has("v"),
        };
        let mut out = Vec::new();
        for t in &transfers {
            if let Err(diag) = session
                .check_write_allowed(&t.src)
                .and_then(|()| session.check_write_allowed(&t.dest))
            {
                session.report(diag);
                continue;
            }
            move_operand(session, "E_MV", t, opts, &mut out);
        }
        Ok(Value::from_bytes(out))
    }
}
