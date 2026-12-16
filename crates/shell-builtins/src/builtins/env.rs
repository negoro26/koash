use serde_json::Value as JsonVal;
use shell_kernel::Session;
use shell_value::{StructuredRecord, Value};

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

simple!(Env, &SIGNATURE, run_env);

fn run_env(session: &mut Session, _args: &[String]) -> Run {
    let records = session
        .vars
        .environment()
        .into_iter()
        .map(|(k, v)| {
            let mut rec = StructuredRecord::new();
            rec.insert("key".to_string(), JsonVal::String(k));
            rec.insert("value".to_string(), JsonVal::String(v));
            rec
        })
        .collect();
    Value::from_records(records)
}
