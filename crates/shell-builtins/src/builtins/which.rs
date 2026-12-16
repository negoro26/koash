use serde_json::Value as JsonVal;
use shell_kernel::Session;
use shell_value::{StructuredRecord, Value};

use crate::builtin::{InputMode, Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature {
    name: "which",
    aliases: &[],
    description: "Locate a shell function or an executable in PATH",
    flags: &[],
    columns: crate::builtin::columns!["name", "path"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
};

simple!(Which, &SIGNATURE, run_which);

fn run_which(session: &mut Session, args: &[String]) -> Run {
    let path_var = session
        .vars
        .get_scalar("PATH")
        .unwrap_or_default()
        .to_string();

    let mut records = Vec::new();
    for cmd in args {
        if session.function(cmd).is_some() {
            let mut rec = StructuredRecord::new();
            rec.insert("name".to_string(), JsonVal::String(cmd.clone()));
            rec.insert("path".to_string(), JsonVal::String("function".to_string()));
            records.push(rec);
            continue;
        }
        let mut found = None;
        for dir in std::env::split_paths(&path_var) {
            let candidate = dir.join(cmd);
            if candidate.is_file() {
                found = Some(candidate.to_string_lossy().to_string());
                break;
            }
        }
        if let Some(p) = found {
            let mut rec = StructuredRecord::new();
            rec.insert("name".to_string(), JsonVal::String(cmd.clone()));
            rec.insert("path".to_string(), JsonVal::String(p));
            records.push(rec);
        }
    }
    Value::from_records(records)
}
