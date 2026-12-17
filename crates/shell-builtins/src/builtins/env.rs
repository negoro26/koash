use shell_kernel::Session;
use shell_value::{Rows, Value, record};

use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature {
    name: "env",
    aliases: &[],
    description: "List environment variables",
    flags: &[],
    columns: crate::builtin::columns!["key", "value"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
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
