use nix::sys::resource::{Resource, getrlimit};
use shell_core::Session;
use shell_core::value::{StructuredDiagnostic, Value};

use super::common::usage_error;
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

enum Op<'a> {
    Show(&'static LimitSpec),
    Set(&'static LimitSpec, &'a str),
}

enum Request<'a> {
    All,
    Ops(Vec<Op<'a>>),
}

fn parse(args: &[String]) -> Result<Request<'_>, StructuredDiagnostic> {
    let mut all = false;
    let mut ops = Vec::new();
    let mut rest = args.iter().peekable();
    while let Some(arg) = rest.next() {
        if arg == "-a" {
            all = true;
            continue;
        }
        if arg == "-S" || arg == "-H" {
            continue;
        }
        let Some(flag) = arg.strip_prefix('-') else {
            return Err(usage_error(format!("ulimit: {arg}: invalid option"), USAGE));
        };
        let mut chars = flag.chars();
        let Some(c) = chars.next() else {
            return Err(usage_error("ulimit: option requires a letter", USAGE));
        };
        if chars.next().is_some() {
            return Err(usage_error(format!("ulimit: {c}: invalid option"), USAGE));
        }
        let Some(spec) = LIMITS.iter().find(|spec| spec.letter == c) else {
            return Err(usage_error(format!("ulimit: {c}: invalid option"), USAGE));
        };
        match rest.next_if(|next| !next.starts_with('-')) {
            Some(value) => ops.push(Op::Set(spec, value)),
            None => ops.push(Op::Show(spec)),
        }
    }
    Ok(if all {
        Request::All
    } else if ops.is_empty() {
        Request::Ops(vec![Op::Show(&FILE_SIZE)])
    } else {
        Request::Ops(ops)
    })
}

fn run_ulimit(session: &mut Session, args: &[String]) -> Run {
    let mut out = String::new();
    match parse(args)? {
        Request::All => {
            for spec in &LIMITS {
                show(&mut out, session, spec, true);
            }
        }
        Request::Ops(ops) => {
            let labelled = ops.len() > 1;
            for op in ops {
                match op {
                    Op::Show(spec) => show(&mut out, session, spec, labelled),
                    Op::Set(spec, text) => set(session, spec, text)?,
                }
            }
        }
    }
    Ok(Value::from_bytes(out.into_bytes()))
}

fn show(out: &mut String, session: &Session, spec: &LimitSpec, labelled: bool) {
    if labelled {
        out.push_str(&spec.label());
    }
    out.push_str(&limit_text(spec, limit_soft(session, spec)));
    out.push('\n');
}

fn set(session: &mut Session, spec: &LimitSpec, text: &str) -> Result<(), StructuredDiagnostic> {
    let Some(resource) = spec.resource else {
        return Err(usage_error(
            format!("ulimit: {}: cannot set", spec.letter),
            USAGE,
        ));
    };
    let new_soft = match text {
        "unlimited" => u64::MAX,
        number => number
            .parse::<u64>()
            .map_err(|_| usage_error(format!("ulimit: {text}: invalid limit"), USAGE))?
            .checked_mul(spec.unit.divisor())
            .ok_or_else(|| usage_error(format!("ulimit: {text}: invalid limit"), USAGE))?,
    };
    let (_, hard) = limit_pair(resource);
    if new_soft > hard {
        return Err(usage_error(
            format!("ulimit: {text}: cannot set limit"),
            USAGE,
        ));
    }
    session.set_soft_limit(resource, new_soft);
    Ok(())
}

fn limit_pair(resource: Resource) -> (u64, u64) {
    getrlimit(resource).unwrap_or((0, 0))
}

fn limit_soft(session: &Session, spec: &LimitSpec) -> u64 {
    match spec.resource {
        Some(resource) => session
            .soft_limit(resource)
            .unwrap_or_else(|| limit_pair(resource).0),
        None => PIPE_BUF,
    }
}

fn limit_text(spec: &LimitSpec, soft: u64) -> String {
    if soft == u64::MAX {
        "unlimited".to_string()
    } else {
        (soft / spec.unit.divisor()).to_string()
    }
}
