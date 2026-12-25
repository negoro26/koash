use nix::sys::resource::Resource;
use shell_core::Session;
use shell_core::value::{Code, StructuredDiagnostic, Value};

use super::common::{parse_digits, usage_error};
use crate::simple;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

const PIPE_BUF: u64 = 4096;
const USAGE: &str = "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]";

#[derive(Clone, Copy)]
enum Unit {
    None,
    Blocks,
    KBytes,
    Bytes,
    Seconds,
    Micros,
    Pipe512,
}

impl Unit {
    const fn divisor(self) -> u64 {
        match self {
            Self::Blocks => 1024,
            Self::Pipe512 => 512,
            Self::KBytes => 1024,
            Self::None | Self::Bytes | Self::Seconds | Self::Micros => 1,
        }
    }

    const fn text(self) -> &'static str {
        match self {
            Self::None => "",
            Self::Blocks => "blocks",
            Self::KBytes => "kbytes",
            Self::Bytes => "bytes",
            Self::Seconds => "seconds",
            Self::Micros => "microseconds",
            Self::Pipe512 => "512 bytes",
        }
    }
}

struct LimitSpec {
    letter: char,
    resource: Option<Resource>,
    name: &'static str,
    unit: Unit,
}

const fn spec(
    letter: char,
    resource: Option<Resource>,
    name: &'static str,
    unit: Unit,
) -> LimitSpec {
    LimitSpec {
        letter,
        resource,
        name,
        unit,
    }
}

const FILE_SIZE: LimitSpec = spec('f', Some(Resource::RLIMIT_FSIZE), "file size", Unit::Blocks);

static LIMITS: [LimitSpec; 17] = [
    spec(
        'R',
        Some(Resource::RLIMIT_RTTIME),
        "real-time non-blocking time",
        Unit::Micros,
    ),
    spec(
        'c',
        Some(Resource::RLIMIT_CORE),
        "core file size",
        Unit::Blocks,
    ),
    spec(
        'd',
        Some(Resource::RLIMIT_DATA),
        "data seg size",
        Unit::KBytes,
    ),
    spec(
        'e',
        Some(Resource::RLIMIT_NICE),
        "scheduling priority",
        Unit::None,
    ),
    FILE_SIZE,
    spec(
        'i',
        Some(Resource::RLIMIT_SIGPENDING),
        "pending signals",
        Unit::None,
    ),
    spec(
        'l',
        Some(Resource::RLIMIT_MEMLOCK),
        "max locked memory",
        Unit::KBytes,
    ),
    spec(
        'm',
        Some(Resource::RLIMIT_RSS),
        "max memory size",
        Unit::KBytes,
    ),
    spec('n', Some(Resource::RLIMIT_NOFILE), "open files", Unit::None),
    spec('p', None, "pipe size", Unit::Pipe512),
    spec(
        'q',
        Some(Resource::RLIMIT_MSGQUEUE),
        "POSIX message queues",
        Unit::Bytes,
    ),
    spec(
        'r',
        Some(Resource::RLIMIT_RTPRIO),
        "real-time priority",
        Unit::None,
    ),
    spec(
        's',
        Some(Resource::RLIMIT_STACK),
        "stack size",
        Unit::KBytes,
    ),
    spec('t', Some(Resource::RLIMIT_CPU), "cpu time", Unit::Seconds),
    spec(
        'u',
        Some(Resource::RLIMIT_NPROC),
        "max user processes",
        Unit::None,
    ),
    spec(
        'v',
        Some(Resource::RLIMIT_AS),
        "virtual memory",
        Unit::KBytes,
    ),
    spec('x', Some(Resource::RLIMIT_LOCKS), "file locks", Unit::None),
];

impl LimitSpec {
    fn label(&self) -> String {
        let unit = match self.unit {
            Unit::None => format!("(-{})", self.letter),
            unit => format!("({}, -{})", unit.text(), self.letter),
        };
        format!("{:<20}{unit:>20} ", self.name)
    }
}

static SIGNATURE: Signature = Signature {
    name: "ulimit",
    description: "Show or set resource limits",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Ulimit, &SIGNATURE, run_ulimit);

#[derive(Clone, Copy, Default)]
struct Which {
    soft: bool,
    hard: bool,
}

struct Request<'a> {
    all: bool,
    which: Which,
    ops: Vec<(&'static LimitSpec, Option<&'a str>)>,
}

fn refused(message: String) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Param, message, None, None)
}

fn parse(args: &[String]) -> Result<Request<'_>, StructuredDiagnostic> {
    let (mut all, mut which) = (false, Which::default());
    let mut ops = Vec::new();
    let mut rest = args.iter().map(String::as_str).peekable();
    while let Some(arg) = rest.next_if(|arg| arg.starts_with('-') && *arg != "-") {
        if arg == "--" {
            break;
        }
        for (at, letter) in arg.char_indices().skip(1) {
            match letter {
                'a' => all = true,
                'S' => which.soft = true,
                'H' => which.hard = true,
                _ => {
                    let Some(spec) = LIMITS.iter().find(|spec| spec.letter == letter) else {
                        let message = format!("ulimit: -{letter}: invalid option");
                        return Err(usage_error(message, USAGE));
                    };
                    let joined = &arg[at + letter.len_utf8()..];
                    let value = if joined.is_empty() {
                        rest.next_if(|next| !next.starts_with('-'))
                    } else {
                        Some(joined)
                    };
                    ops.push((spec, value));
                    break;
                }
            }
        }
    }
    if ops.is_empty() {
        ops.push((&FILE_SIZE, rest.next()));
    }
    Ok(Request { all, which, ops })
}

fn run_ulimit(session: &mut Session, args: &[String]) -> Run {
    let mut out = String::new();
    let Request { all, which, ops } = parse(args)?;
    if all {
        for spec in &LIMITS {
            show(&mut out, session, spec, which, true);
        }
        return Ok(Value::from_bytes(out.into_bytes()));
    }
    let labelled = ops.len() > 1;
    for (spec, value) in ops {
        match value {
            None => show(&mut out, session, spec, which, labelled),
            Some(text) => set(session, spec, which, text)?,
        }
    }
    Ok(Value::from_bytes(out.into_bytes()))
}

fn show(out: &mut String, session: &Session, spec: &LimitSpec, which: Which, labelled: bool) {
    if labelled {
        out.push_str(&spec.label());
    }
    let (soft, hard) = match spec.resource {
        Some(resource) => session.limits(resource),
        None => (PIPE_BUF, PIPE_BUF),
    };
    let shown = if which.hard && !which.soft {
        hard
    } else {
        soft
    };
    out.push_str(&limit_text(spec, shown));
    out.push('\n');
}

fn set(
    session: &mut Session,
    spec: &LimitSpec,
    which: Which,
    text: &str,
) -> Result<(), StructuredDiagnostic> {
    let cannot = |why: &str| {
        let name = spec.name;
        refused(format!("ulimit: {name}: cannot modify limit: {why}"))
    };
    let Some(resource) = spec.resource else {
        return Err(cannot("Invalid argument"));
    };
    let (soft, hard) = session.limits(resource);
    let value = match text {
        "unlimited" => u64::MAX,
        "soft" => soft,
        "hard" => hard,
        number => parse_digits(number)
            .and_then(|n| n.checked_mul(spec.unit.divisor()))
            .ok_or_else(|| refused(format!("ulimit: {text}: invalid number")))?,
    };
    let both = which.soft == which.hard;
    let new_hard = if both || which.hard { value } else { hard };
    let new_soft = if both || which.soft { value } else { soft };
    if new_soft > new_hard {
        return Err(cannot("Invalid argument"));
    }
    if new_hard > hard {
        return Err(cannot("Operation not permitted"));
    }
    session.set_limits(resource, (new_soft, new_hard));
    Ok(())
}

fn limit_text(spec: &LimitSpec, soft: u64) -> String {
    if soft == u64::MAX {
        "unlimited".to_string()
    } else {
        (soft / spec.unit.divisor()).to_string()
    }
}
