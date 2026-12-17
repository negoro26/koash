use shell_kernel::Session;
use shell_value::{Rows, StructuredDiagnostic, Value, record};

use crate::builtin::{Builtin, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Ps;

record! {
    struct PsRow<'a> {
        cmdline: &'a str,
        name: &'a str,
        pid: u64,
        state: &'a str,
    }
}

static SIGNATURE: Signature = Signature {
    name: "ps",
    aliases: &[],
    description: "List running processes",
    flags: &[],
    columns: crate::builtin::columns!["pid", "name", "state", "cmdline"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Skip,
    strict_options: false,
};

impl Builtin for Ps {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        _args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let mut procs = Vec::new();
        let entries = std::fs::read_dir("/proc")
            .map_err(|e| StructuredDiagnostic::from_io("E_PS", &e, None))?;
        for entry_res in entries {
            let Ok(entry) = entry_res else {
                continue;
            };
            let Ok(pid) = entry.file_name().to_string_lossy().parse::<u32>() else {
                continue;
            };
            let Ok(stat_str) = std::fs::read_to_string(entry.path().join("stat")) else {
                continue;
            };
            let (name, state) = parse_proc_stat(&stat_str);
            let cmdline = std::fs::read(entry.path().join("cmdline"))
                .map(|b| {
                    b.split(|&c| c == 0)
                        .filter(|s| !s.is_empty())
                        .map(|s| String::from_utf8_lossy(s).to_string())
                        .collect::<Vec<_>>()
                        .join(" ")
                })
                .unwrap_or_default();
            procs.push((pid, name, state, cmdline));
        }
        procs.sort_by_key(|proc| proc.0);
        let mut rows = Rows::of::<PsRow>(procs.len());
        for (pid, name, state, cmdline) in &procs {
            rows.push(&PsRow {
                cmdline,
                name,
                pid: u64::from(*pid),
                state,
            });
        }
        Ok(Value::from_batch(rows.finish_or_empty()))
    }
}

fn parse_proc_stat(stat: &str) -> (String, String) {
    let (Some(l), Some(r)) = (stat.find('('), stat.rfind(')')) else {
        return (String::new(), String::new());
    };
    (
        stat.get(l + 1..r).unwrap_or("").to_string(),
        stat.get(r + 2..r + 3).unwrap_or("").to_string(),
    )
}
