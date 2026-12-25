use shell_core::Session;
use shell_core::value::{Code, StructuredDiagnostic, Value};

use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};

static SIGNATURE: Signature = Signature {
    name: "umask",
    description: "Show or set the file creation mask",
    flags: &[
        Flag::short_switch('S', "print the mask in symbolic form"),
        Flag::short_switch('p', "print in a form that can be reused as input"),
    ],
    tx: TxPolicy::Skip,
    options_first: true,
    ..Signature::BASE
};

simple!(Umask, &SIGNATURE, run_umask);

const CLASSES: [(char, u32); 3] = [('u', 0o700), ('g', 0o070), ('o', 0o007)];
const PERMS: [(char, u32); 3] = [('r', 0o444), ('w', 0o222), ('x', 0o111)];

fn run_umask(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let Some(mode) = args.operands.first() else {
        let shown = if args.has("S") {
            symbolic(session.umask)
        } else {
            format!("{:04o}", session.umask)
        };
        let prefix = match (args.has("p"), args.has("S")) {
            (true, true) => "umask -S ",
            (true, false) => "umask ",
            (false, _) => "",
        };
        return Ok(Value::from_bytes(format!("{prefix}{shown}\n").into_bytes()));
    };
    let mask = if mode.starts_with(|c: char| c.is_ascii_digit()) {
        parse_octal(mode)?
    } else {
        parse_symbolic(mode, !session.umask & 0o777)?
    };
    session.set_umask(mask);
    if args.has("S") {
        return Ok(Value::from_bytes(
            format!("{}\n", symbolic(mask)).into_bytes(),
        ));
    }
    Ok(Value::Empty)
}

fn umask_error(message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Umask, format!("umask: {message}"), None, None)
}

fn parse_octal(text: &str) -> Result<u32, StructuredDiagnostic> {
    u32::from_str_radix(text, 8)
        .ok()
        .filter(|mask| text.bytes().all(|b| b.is_ascii_digit()) && *mask <= 0o7777)
        .map(|mask| mask & 0o777)
        .ok_or_else(|| umask_error(format!("{text}: octal number out of range")))
}

fn symbolic(mask: u32) -> String {
    let allowed = !mask & 0o777;
    let class = |(name, bits): (char, u32)| {
        let held: String = PERMS
            .iter()
            .filter(|(_, perm)| allowed & bits & perm != 0)
            .map(|(letter, _)| *letter)
            .collect();
        format!("{name}={held}")
    };
    CLASSES.map(class).join(",")
}

fn parse_symbolic(text: &str, mut allowed: u32) -> Result<u32, StructuredDiagnostic> {
    let mut chars = text.chars().peekable();
    loop {
        let mut who = 0;
        while let Some(bits) = chars.peek().and_then(|&c| who_bits(c)) {
            who |= bits;
            chars.next();
        }
        if who == 0 {
            who = 0o777;
        }
        let mut applied = false;
        while let Some(op) = chars.next_if(|c| matches!(c, '=' | '+' | '-')) {
            applied = true;
            let mut bits = 0;
            while let Some(c) = chars.next_if(|c| !matches!(c, '=' | '+' | '-' | ',')) {
                bits |= match c {
                    's' | 't' | 'X' => 0,
                    'u' | 'g' | 'o' => copy_class(allowed, c),
                    _ => PERMS
                        .iter()
                        .find(|(letter, _)| *letter == c)
                        .map(|(_, perm)| *perm)
                        .ok_or_else(|| {
                            umask_error(format!("`{c}': invalid symbolic mode character"))
                        })?,
                } & who;
            }
            allowed = match op {
                '=' => (allowed & !who) | bits,
                '+' => allowed | bits,
                _ => allowed & !bits,
            };
        }
        if !applied {
            let seen = chars.peek().map(char::to_string).unwrap_or_default();
            return Err(umask_error(format!(
                "`{seen}': invalid symbolic mode operator"
            )));
        }
        if chars.next().is_none() {
            return Ok(!allowed & 0o777);
        }
    }
}

fn who_bits(c: char) -> Option<u32> {
    match c {
        'a' => Some(0o777),
        _ => CLASSES
            .iter()
            .find(|(name, _)| *name == c)
            .map(|(_, bits)| *bits),
    }
}

fn copy_class(allowed: u32, from: char) -> u32 {
    let (shift, bits) = match from {
        'u' => (6, 0o700),
        'g' => (3, 0o070),
        _ => (0, 0o007),
    };
    let held = (allowed & bits) >> shift;
    held << 6 | held << 3 | held
}
