use shell_kernel::Session;
use shell_value::{Rows, Value, record};

use crate::builtin::{Run, Signature, simple};

static SIGNATURE: Signature = Signature {
    name: "env",
    description: "List environment variables",
    columns: crate::builtin::columns!["key", "value"],
    ..Signature::BASE
};

record! { struct EnvRow<'a> { key: &'a str, value: &'a str } }

simple!(Env, &SIGNATURE, run_env);

fn run_env(session: &mut Session, _args: &[String]) -> Run {
    let mut rows = Rows::of::<EnvRow>(0);
    for (key, value) in session.vars.environment() {
        rows.push(&EnvRow {
            key: &key,
            value: &value,
        });
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
