use shell_kernel::Session;
use shell_value::{Code, Record, Rows, StructuredDiagnostic, Value, record};

use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, simple};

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
    strict_options: true,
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
        session.cwd.clone()
    };
    let mut rows = Rows::of::<PwdRow>(1);
    rows.push(&PwdRow {
        path: &path.to_string_lossy(),
    });
    Ok(Value::from_batch(rows.finish()))
}
