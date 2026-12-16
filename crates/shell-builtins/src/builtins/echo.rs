use shell_kernel::Session;
use shell_value::Value;

use crate::args::Args;
use crate::builtin::{Flag, Placement, Run, Signature, TxPolicy, simple};

static SIGNATURE: Signature = Signature::new(
    "echo",
    "Print arguments as raw text",
    &[
        Flag::short_switch('n', "do not print the trailing newline"),
        Flag::short_switch('e', "interpret backslash escapes"),
        Flag::short_switch('E', "disable backslash escape interpretation"),
    ],
    &[],
    Placement::Any,
    TxPolicy::Track,
    false,
);

simple!(Echo, &SIGNATURE, run_echo);

fn run_echo(_session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse_leading(&SIGNATURE, args)?;
    let expand = args.has("e");
    let mut out = Vec::new();
    let mut stop = false;
    for (i, arg) in args.operands.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        if expand {
            let (bytes, halted) = shell_kernel::printf::decode_escapes(arg, true);
            out.extend_from_slice(&bytes);
            if halted {
                stop = true;
                break;
            }
        } else {
            out.extend_from_slice(arg.as_bytes());
        }
    }
    if !args.has("n") && !stop {
        out.push(b'\n');
    }
    Ok(Value::from_bytes(out))
}
