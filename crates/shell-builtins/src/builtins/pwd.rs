use shell_core::Session;
use shell_core::value::{Code, Record, Rows, StructuredDiagnostic, Value, record};

use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "pwd",
    description: "Print current working directory",
    flags: &[
        Flag::short_switch(
            'L',
            "print the logical directory, symlinks as entered (default)",
        ),
        Flag::short_switch('P', "print the physical directory, symlinks resolved"),
    ],
    columns: <PwdRow<'static> as Record>::COLUMNS,
    options_first: true,
    ..Signature::BASE
};

record! { struct PwdRow<'a> { path: &'a str } }

simple!(Pwd, &SIGNATURE, run_pwd);

fn run_pwd(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let path = if args.last_of(&["L", "P"]) == Some("P") {
        session
            .cwd
            .canonicalize()
            .map_err(|e| StructuredDiagnostic::from_io(Code::Pwd, &e, None))?
    } else {
        session.cwd.to_path_buf()
    };
    let mut rows = Rows::of::<PwdRow>(1);
    rows.push(&PwdRow {
        path: &path.to_string_lossy(),
    });
    Ok(Value::from_batch(rows.finish()))
}
