use shell_core::Session;
use shell_core::value::Value;

use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "echo",
    description: "Print arguments as raw text",
    flags: &[
        Flag::short_switch('n', "do not print the trailing newline"),
        Flag::short_switch('e', "interpret backslash escapes"),
        Flag::short_switch('E', "disable backslash escape interpretation"),
    ],
    ..Signature::BASE
};

simple!(Echo, &SIGNATURE, run_echo);

fn run_echo(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse_leading(&SIGNATURE, args)?;
    let expand = !args.has("E") && (args.has("e") || session.options.xpg_echo);
    let mut out = Vec::new();
    let mut stop = false;
    for (i, arg) in args.operands.iter().enumerate() {
        if i > 0 {
            out.push(b' ');
        }
        if expand {
            let (bytes, halted) = shell_core::sys::printf::decode_escapes(arg, true);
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
