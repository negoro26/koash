use shell_kernel::Session;
use shell_value::{StructuredDiagnostic, Value};

use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

pub(super) struct Echo;

static SIGNATURE: Signature = Signature {
    name: "echo",
    aliases: &[],
    description: "Print arguments as raw text",
    flags: &[
        Flag::short_switch('n', "do not print the trailing newline"),
        Flag::short_switch('e', "interpret backslash escapes"),
        Flag::short_switch('E', "disable backslash escape interpretation"),
    ],
    columns: &[],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: false,
};

impl Builtin for Echo {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        _session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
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
}
