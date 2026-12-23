use std::os::unix::fs::PermissionsExt;

use shell_core::Session;
use shell_core::value::{Code, FileMode, OrBlank, Record, Rows, UnixTime, Value, record};

use super::common::{kind_of, metadata_operand, usage_error};
use super::fs_ops::fail_io;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Run, Signature};

record! {
    struct StatRow<'a> {
        kind: &'a str,
        mode: FileMode,
        modified: OrBlank<UnixTime>,
        path: &'a str,
        readonly: bool,
        size: u64,
    }
}

static SIGNATURE: Signature = Signature {
    name: "stat",
    description: "Inspect file or directory metadata",
    columns: <StatRow<'static> as Record>::COLUMNS,
    strict_options: true,
    ..Signature::BASE
};

builtin!(Stat, &SIGNATURE, run, system_text = system_text);

fn system_text(args: &[String]) -> bool {
    Args::parse(&SIGNATURE, args).is_ok_and(|args| !args.operands.is_empty())
}

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.operands.is_empty() {
        return Err(usage_error(
            "stat requires at least one path",
            "stat <path>...",
        ));
    }
    let mut rows = Rows::of::<StatRow>(0);
    for arg in &args.operands {
        let meta = match metadata_operand(session, arg, false) {
            Ok((_, meta)) => meta,
            Err(e) => {
                fail_io(session, Code::Stat, format!("cannot stat '{arg}'"), &e);
                continue;
            }
        };
        let perms = meta.permissions();
        rows.push(&StatRow {
            kind: kind_of(&meta),
            mode: FileMode(perms.mode() & 0o7777),
            modified: OrBlank(UnixTime::from_system(meta.modified())),
            path: arg,
            readonly: perms.readonly(),
            size: meta.len(),
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
