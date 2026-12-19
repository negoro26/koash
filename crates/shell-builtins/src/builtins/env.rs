use shell_core::Session;
use shell_core::value::{Record, Rows, Value, record};

use crate::simple;
use shell_core::exec::builtin::{Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "env",
    description: "List environment variables",
    columns: <EnvRow<'static> as Record>::COLUMNS,
    takes_arguments: false,
    ..Signature::BASE
};

record! { struct EnvRow<'a> { key: &'a str, value: &'a str, #[text] line: &'a str } }

simple!(Env, &SIGNATURE, run_env);

fn run_env(session: &mut Session, _args: &[String]) -> Run {
    let mut rows = Rows::of::<EnvRow>(0);
    for (key, value) in session.vars.environment() {
        let line = format!("{key}={value}");
        rows.push(&EnvRow {
            key: &key,
            value: &value,
            line: &line,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
