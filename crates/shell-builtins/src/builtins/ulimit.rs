use nix::sys::resource::{Resource, getrlimit};
use shell_kernel::Session;
use shell_value::Value;

use super::common::usage_error;
use crate::builtin::{Run, Signature, TxPolicy, simple};

const PIPE_BUF: u64 = 4096;
const USAGE: &str = "ulimit [-SHabcdefiklmnpqrstuvxPRT] [limit]";

struct LimitSpec {
    letter: char,
    resource: Option<Resource>,
    divisor: u64,
    label: &'static str,
}

const FILE_SIZE: LimitSpec = LimitSpec {
    letter: 'f',
    resource: Some(Resource::RLIMIT_FSIZE),
    divisor: 512,
    label: "file size                   (blocks, -f) ",
};

static LIMITS: [LimitSpec; 17] = [
    LimitSpec {
        letter: 'R',
        resource: Some(Resource::RLIMIT_RTTIME),
        divisor: 1,
        label: "real-time non-blocking time  (microseconds, -R) ",
    },
    LimitSpec {
        letter: 'c',
        resource: Some(Resource::RLIMIT_CORE),
        divisor: 512,
        label: "core file size              (blocks, -c) ",
    },
    LimitSpec {
        letter: 'd',
        resource: Some(Resource::RLIMIT_DATA),
        divisor: 1024,
        label: "data seg size               (kbytes, -d) ",
    },
    LimitSpec {
        letter: 'e',
        resource: Some(Resource::RLIMIT_NICE),
        divisor: 1,
        label: "scheduling priority                 (-e) ",
    },
    FILE_SIZE,
    LimitSpec {
        letter: 'i',
        resource: Some(Resource::RLIMIT_SIGPENDING),
        divisor: 1,
        label: "pending signals                     (-i) ",
    },
    LimitSpec {
        letter: 'l',
        resource: Some(Resource::RLIMIT_MEMLOCK),
        divisor: 1024,
        label: "max locked memory           (kbytes, -l) ",
    },
    LimitSpec {
        letter: 'm',
        resource: Some(Resource::RLIMIT_RSS),
        divisor: 1024,
        label: "max memory size             (kbytes, -m) ",
    },
    LimitSpec {
        letter: 'n',
        resource: Some(Resource::RLIMIT_NOFILE),
        divisor: 1,
        label: "open files                          (-n) ",
    },
    LimitSpec {
        letter: 'p',
        resource: None,
        divisor: 512,
        label: "pipe size                (512 bytes, -p) ",
    },
    LimitSpec {
        letter: 'q',
        resource: Some(Resource::RLIMIT_MSGQUEUE),
        divisor: 1,
        label: "POSIX message queues         (bytes, -q) ",
    },
    LimitSpec {
        letter: 'r',
        resource: Some(Resource::RLIMIT_RTPRIO),
        divisor: 1,
        label: "real-time priority                  (-r) ",
    },
    LimitSpec {
        letter: 's',
        resource: Some(Resource::RLIMIT_STACK),
        divisor: 1024,
        label: "stack size                  (kbytes, -s) ",
    },
    LimitSpec {
        letter: 't',
        resource: Some(Resource::RLIMIT_CPU),
        divisor: 1,
        label: "cpu time                   (seconds, -t) ",
    },
    LimitSpec {
        letter: 'u',
        resource: Some(Resource::RLIMIT_NPROC),
        divisor: 1,
        label: "max user processes                  (-u) ",
    },
    LimitSpec {
        letter: 'v',
        resource: Some(Resource::RLIMIT_AS),
        divisor: 1024,
        label: "virtual memory              (kbytes, -v) ",
    },
    LimitSpec {
        letter: 'x',
        resource: Some(Resource::RLIMIT_LOCKS),
        divisor: 1,
        label: "file locks                          (-x) ",
    },
];

static SIGNATURE: Signature = Signature {
    name: "ulimit",
    description: "Show or set resource limits",
    tx: TxPolicy::Skip,
    ..Signature::BASE
};

simple!(Ulimit, &SIGNATURE, run_ulimit);

fn run_ulimit(session: &mut Session, args: &[String]) -> Run {
    let mut all = false;
    let mut letter_spec: Option<&LimitSpec> = None;
    let mut value: Option<&str> = None;
    let mut rest = args.iter();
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
        letter_spec = Some(spec);
        value = rest.next().map(String::as_str);
    }
    let mut out = String::new();
    if all {
        for spec in &LIMITS {
            out.push_str(spec.label);
            out.push_str(&limit_text(spec, limit_soft(session, spec)));
            out.push('\n');
        }
    } else if let Some(spec) = letter_spec {
        match value {
            None => {
                out.push_str(&limit_text(spec, limit_soft(session, spec)));
                out.push('\n');
            }
            Some(text) => {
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
                        .checked_mul(spec.divisor)
                        .ok_or_else(|| {
                            usage_error(format!("ulimit: {text}: invalid limit"), USAGE)
                        })?,
                };
                let (_, hard) = limit_pair(resource);
                if new_soft > hard {
                    return Err(usage_error(
                        format!("ulimit: {text}: cannot set limit"),
                        USAGE,
                    ));
                }
                session.set_soft_limit(resource, new_soft);
            }
        }
    } else {
        out.push_str(&limit_text(&FILE_SIZE, limit_soft(session, &FILE_SIZE)));
        out.push('\n');
    }
    Ok(Value::from_bytes(out.into_bytes()))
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
        (soft / spec.divisor).to_string()
    }
}
