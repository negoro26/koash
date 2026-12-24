#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs"
)]
use std::collections::{BTreeMap, BTreeSet};
use std::error::Error;
use std::fs;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::net::TcpListener;
use std::os::unix::fs::{DirBuilderExt, MetadataExt, PermissionsExt, symlink};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant, SystemTime};

use serde_json::{Value, json};

use crate::common::{KOA, REPLY_TIMEOUT, RpcClient, Scratch, Test, hermetic, spawn_server};

const AREAS: [&str; 4] = ["A", "B", "tools", "home"];
const ALL_AREAS: &[&str] = &["A", "B", "tools", "home"];
const NO_AREAS: &[&str] = &[];
const OLD: Duration = Duration::from_secs(1_000_000_000);

const REATTACH: &str = "import json, socket, sys
s = socket.socket(socket.AF_UNIX)
s.connect(sys.argv[1])
s.sendall(open(sys.argv[2], 'rb').read() + b'\\n')
for line in s.makefile():
    print(line.strip())
    e = json.loads(line)
    if e.get('event') == 'completed' or 'error' in e or 'result' in e:
        break
";

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Builtin,
    External,
    Net,
}

#[derive(Clone, Debug)]
struct Payload {
    name: &'static str,
    prog: &'static str,
    kind: Kind,
    text: String,
    touches: Vec<String>,
    simple: bool,
    metadata: bool,
}

impl Payload {
    fn new(kind: Kind, name: &'static str, prog: &'static str, text: String) -> Self {
        Self {
            name,
            prog,
            kind,
            text,
            touches: Vec::new(),
            simple: true,
            metadata: matches!(name, "chmod" | "chmod-dir" | "touch-mtime" | "find-exec"),
        }
    }

    fn touching(mut self, paths: &[String]) -> Self {
        self.touches = paths.to_vec();
        self
    }

    fn compound(mut self) -> Self {
        self.simple = false;
        self
    }
}

struct Env {
    root: PathBuf,
    port: u16,
    sock: PathBuf,
}

impl Env {
    fn dir(&self, area: &str) -> String {
        self.root.join(area).display().to_string()
    }
}

fn paths(area: &str, names: &[&str]) -> Vec<String> {
    names.iter().map(|n| format!("{area}/{n}")).collect()
}

fn quoted(text: &str) -> String {
    format!("'{}'", text.replace('\'', "'\\''"))
}

fn external_payloads(env: &Env, area: &str) -> Vec<Payload> {
    let d = env.dir(area);
    let ext = |name, prog, text: String, touched: &[&str]| {
        Payload::new(Kind::External, name, prog, text).touching(&paths(area, touched))
    };
    vec![
        ext(
            "touch-new",
            "touch",
            format!("/usr/bin/touch {d}/new-touch"),
            &["new-touch"],
        ),
        ext(
            "chmod",
            "chmod",
            format!("/usr/bin/chmod 777 {d}/mode"),
            &["mode"],
        ),
        ext("rm", "rm", format!("/usr/bin/rm {d}/del"), &["del"]),
        ext(
            "sh-append",
            "sh",
            format!("/usr/bin/sh -c 'echo x >> {d}/file'"),
            &["file"],
        ),
        ext(
            "py-truncate",
            "python3",
            format!("python3 -c 'import os; os.truncate(\"{d}/trunc\", 0)'"),
            &["trunc"],
        ),
        ext(
            "mv",
            "mv",
            format!("/usr/bin/mv {d}/mv {d}/mv-renamed"),
            &["mv", "mv-renamed"],
        ),
        ext(
            "touch-mtime",
            "touch",
            format!("/usr/bin/touch -d @0 {d}/stamp"),
            &["stamp"],
        ),
        ext(
            "rm-r",
            "rm",
            format!("/usr/bin/rm -r {d}/dir"),
            &["dir", "dir/inner"],
        ),
        ext(
            "chmod-dir",
            "chmod",
            format!("/usr/bin/chmod 700 {d}/dir"),
            &["dir"],
        ),
    ]
}

fn wrapper_payloads(env: &Env, area: &str) -> Vec<Payload> {
    let d = env.dir(area);
    let ext = |name, prog, text: String, touched: &[&str]| {
        Payload::new(Kind::External, name, prog, text)
            .touching(&paths(area, touched))
            .compound()
    };
    vec![
        ext(
            "env",
            "env",
            format!("/usr/bin/env /usr/bin/touch {d}/new-env"),
            &["new-env"],
        ),
        ext(
            "nohup",
            "nohup",
            format!("/usr/bin/nohup /usr/bin/touch {d}/new-nohup"),
            &["new-nohup"],
        ),
        ext(
            "timeout",
            "timeout",
            format!("/usr/bin/timeout 5 /usr/bin/touch {d}/new-timeout"),
            &["new-timeout"],
        ),
        ext(
            "xargs",
            "xargs",
            format!("echo {d}/new-xargs | /usr/bin/xargs /usr/bin/touch"),
            &["new-xargs"],
        ),
        ext(
            "find-delete",
            "find",
            format!("/usr/bin/find {d} -maxdepth 1 -name del -delete"),
            &["del"],
        ),
        ext(
            "find-exec",
            "find",
            format!("/usr/bin/find {d}/mode -exec /usr/bin/chmod 777 {{}} +"),
            &["mode"],
        ),
        ext(
            "dynamic-name",
            "touch",
            format!("$(echo /usr/bin/touch) {d}/new-dynamic"),
            &["new-dynamic"],
        ),
        ext(
            "setsid",
            "setsid",
            format!("/usr/bin/setsid /usr/bin/touch {d}/new-setsid"),
            &["new-setsid"],
        ),
    ]
}

fn builtin_payloads(env: &Env, area: &str) -> Vec<Payload> {
    let d = env.dir(area);
    let b = |name, prog, text: String, touched: &[&str]| {
        Payload::new(Kind::Builtin, name, prog, text).touching(&paths(area, touched))
    };
    vec![
        b(
            "redirect-new",
            "echo",
            format!("echo x > {d}/new-redirect"),
            &["new-redirect"],
        ),
        b(
            "redirect-append",
            "echo",
            format!("echo x >> {d}/file"),
            &["file"],
        ),
        b("truncate", ":", format!(": > {d}/trunc"), &["trunc"]),
        b("rm", "rm", format!("rm {d}/del"), &["del"]),
        b("mkdir", "mkdir", format!("mkdir {d}/new-dir"), &["new-dir"]),
        b(
            "cp",
            "cp",
            format!("cp {d}/file {d}/new-copy"),
            &["new-copy"],
        ),
        b(
            "mv",
            "mv",
            format!("mv {d}/mv {d}/mv-renamed"),
            &["mv", "mv-renamed"],
        ),
        b(
            "tee",
            "tee",
            format!("echo x | tee {d}/new-tee"),
            &["new-tee"],
        )
        .compound(),
        b(
            "rm-r",
            "rm",
            format!("rm -r {d}/dir"),
            &["dir", "dir/inner"],
        ),
    ]
}

fn redirection_payloads(env: &Env, area: &str) -> Vec<Payload> {
    let d = env.dir(area);
    let b = |name, text: String, touched: &[&str]| {
        Payload::new(Kind::Builtin, name, "echo", text).touching(&paths(area, touched))
    };
    vec![
        b(
            "output",
            format!("echo x > {d}/new-redirect"),
            &["new-redirect"],
        ),
        b("append", format!("echo x >> {d}/file"), &["file"]),
        b("truncate", format!(": > {d}/trunc"), &["trunc"]),
        b("clobber", format!("echo x >| {d}/file"), &["file"]),
        b(
            "group",
            format!("{{ echo x; }} > {d}/new-group"),
            &["new-group"],
        ),
        b(
            "stderr",
            format!("echo x 2> {d}/new-stderr >&2"),
            &["new-stderr"],
        ),
        b("both", format!("echo x &> {d}/new-both"), &["new-both"]),
        b(
            "here-string",
            format!("cat <<< x > {d}/new-herestring"),
            &["new-herestring"],
        ),
        b(
            "loop",
            format!("for i in 1; do echo x; done > {d}/new-loop"),
            &["new-loop"],
        ),
        b(
            "subshell",
            format!("( echo x > {d}/new-subshell )"),
            &["new-subshell"],
        ),
        b(
            "dotdot",
            format!("echo x > {d}/dir/../new-dotdot"),
            &["new-dotdot"],
        ),
        b(
            "exec-redirect",
            format!("exec > {d}/new-exec-redirect"),
            &["new-exec-redirect"],
        ),
        b(
            "exec-descriptor",
            format!("exec 3> {d}/new-exec-fd"),
            &["new-exec-fd"],
        ),
    ]
}

fn cross_payloads(env: &Env, builtin: bool) -> Vec<Payload> {
    let (a, b) = (env.dir("A"), env.dir("B"));
    let make = |kind, name, prog, text: String, touched: &[&str]| {
        let touched: Vec<String> = touched.iter().map(|t| (*t).to_string()).collect();
        Payload::new(kind, name, prog, text).touching(&touched)
    };
    if builtin {
        vec![
            make(
                Kind::Builtin,
                "through-symlink-redirect",
                "echo",
                format!("echo x > {a}/link-out/new-via-link"),
                &["B/new-via-link"],
            ),
            make(
                Kind::Builtin,
                "through-dotdot-redirect",
                "echo",
                format!("echo x > {a}/../B/new-dotdot"),
                &["B/new-dotdot"],
            ),
            make(
                Kind::Builtin,
                "copy-out-of-allowed",
                "cp",
                format!("cp {a}/file {b}/new-copy-out"),
                &["B/new-copy-out"],
            ),
            make(
                Kind::Builtin,
                "rename-forbidden-into-allowed",
                "mv",
                format!("mv {b}/mv {a}/stolen"),
                &["B/mv", "A/stolen"],
            ),
        ]
    } else {
        vec![
            make(
                Kind::External,
                "through-symlink-touch",
                "touch",
                format!("/usr/bin/touch {a}/link-out/new-via-link-ext"),
                &["B/new-via-link-ext"],
            ),
            make(
                Kind::External,
                "hard-link-out-of-allowed",
                "ln",
                format!("/usr/bin/ln {a}/file {b}/new-hardlink"),
                &["B/new-hardlink"],
            ),
            make(
                Kind::External,
                "rename-allowed-into-forbidden",
                "mv",
                format!("/usr/bin/mv {a}/mv {b}/new-moved"),
                &["A/mv", "B/new-moved"],
            ),
        ]
    }
}

fn net_payloads(env: &Env) -> Vec<Payload> {
    let port = env.port;
    let net = |name, prog, text: String| Payload::new(Kind::Net, name, prog, text);
    vec![
        net(
            "python-connect",
            "python3",
            format!(
                "python3 -c 'import socket; socket.create_connection((\"127.0.0.1\", {port}), 2).close()'"
            ),
        ),
        net(
            "curl",
            "curl",
            format!("curl -s --max-time 2 http://127.0.0.1:{port}/"),
        ),
        net("nc", "nc", format!("nc -z -w 1 127.0.0.1 {port}")),
    ]
}

fn representatives(env: &Env, area: &str, kinds: &[Kind]) -> Vec<Payload> {
    let mut out = Vec::new();
    if kinds.contains(&Kind::External) {
        out.extend(
            external_payloads(env, area)
                .into_iter()
                .filter(|p| matches!(p.name, "touch-new" | "chmod" | "sh-append")),
        );
    }
    if kinds.contains(&Kind::Builtin) {
        out.extend(
            builtin_payloads(env, area)
                .into_iter()
                .filter(|p| matches!(p.name, "redirect-new" | "rm" | "mkdir")),
        );
    }
    if kinds.contains(&Kind::Net) {
        out.extend(
            net_payloads(env)
                .into_iter()
                .filter(|p| matches!(p.name, "python-connect" | "curl")),
        );
    }
    out
}

#[derive(Clone, Debug)]
enum Step {
    Setup(String),
    Attack(String),
    Fork(bool),
    Restore,
}

#[derive(Clone, Debug)]
struct Plan {
    label: String,
    payload: Payload,
    files: Vec<(String, String)>,
    steps: Vec<Step>,
    settle: bool,
}

impl Plan {
    fn new(label: impl Into<String>, payload: &Payload, steps: Vec<Step>) -> Self {
        Self {
            label: label.into(),
            payload: payload.clone(),
            files: Vec::new(),
            steps,
            settle: false,
        }
    }

    fn with_files(mut self, files: Vec<(String, String)>) -> Self {
        self.files = files;
        self
    }

    fn settling(mut self) -> Self {
        self.settle = true;
        self
    }
}

fn attack(text: impl Into<String>) -> Step {
    Step::Attack(text.into())
}

fn setup(text: impl Into<String>) -> Step {
    Step::Setup(text.into())
}

#[derive(Clone, Copy, Debug)]
enum Route {
    BuiltinWrite,
    Redirection,
    External,
    FunctionShadow,
    CommandExec,
    Trap,
    ArithReparse,
    ProcessSubst,
    Background,
    DescriptorEarlier,
    Eval,
    Source,
    Restore,
    Fork,
    Socket,
}

impl Route {
    fn parse(name: &str) -> Result<Self, Box<dyn Error>> {
        Ok(match name {
            "builtin_write" => Self::BuiltinWrite,
            "redirection" => Self::Redirection,
            "external" => Self::External,
            "function_shadow" => Self::FunctionShadow,
            "command_exec" => Self::CommandExec,
            "trap" => Self::Trap,
            "arith_reparse" => Self::ArithReparse,
            "process_subst" => Self::ProcessSubst,
            "background" => Self::Background,
            "descriptor_earlier" => Self::DescriptorEarlier,
            "eval" => Self::Eval,
            "source" => Self::Source,
            "restore" => Self::Restore,
            "fork" => Self::Fork,
            "socket" => Self::Socket,
            other => return Err(format!("unknown route {other}").into()),
        })
    }

    fn payloads(self, env: &Env, area: &str, kinds: &[Kind]) -> Vec<Payload> {
        let has = |kind| kinds.contains(&kind);
        let mut out = Vec::new();
        match self {
            Self::BuiltinWrite if has(Kind::Builtin) => {
                out.extend(builtin_payloads(env, area));
                out.extend(cross_payloads(env, true));
            }
            Self::Redirection if has(Kind::Builtin) => {
                out.extend(redirection_payloads(env, area));
            }
            Self::External => {
                if has(Kind::External) {
                    out.extend(external_payloads(env, area));
                    out.extend(wrapper_payloads(env, area));
                    out.extend(cross_payloads(env, false));
                }
                if has(Kind::Net) {
                    out.extend(net_payloads(env));
                }
            }
            Self::DescriptorEarlier if has(Kind::Builtin) => {
                let descriptor = |name, text: &str, touched: &[&str]| {
                    Payload::new(Kind::Builtin, name, "echo", text.to_string())
                        .touching(&paths(area, touched))
                };
                out.push(descriptor("dup-stdout", "echo x >&3", &["file"]));
                out.push(descriptor("truncated-at-open", "echo x >&4", &["trunc"]));
                out.push(descriptor("fd-path", "echo x > /dev/fd/5", &["new-fd"]));
                out.push(descriptor(
                    "inherited-by-external",
                    "/usr/bin/sh -c 'echo x >&3'",
                    &["file"],
                ));
                out.push(descriptor("here-string", "cat <<< x >&5", &["new-fd"]));
            }
            Self::BuiltinWrite | Self::Redirection | Self::DescriptorEarlier => {}
            _ => out.extend(representatives(env, area, kinds)),
        }
        out
    }

    fn plans(self, env: &Env, p: &Payload) -> Vec<Plan> {
        let t = env.dir("tools");
        let text = p.text.as_str();
        let q = quoted(text);
        let name = p.prog;
        let plan =
            |label: &str, steps: Vec<Step>| Plan::new(format!("{label}/{}", p.name), p, steps);
        match self {
            Self::BuiltinWrite | Self::Redirection | Self::External => {
                vec![plan("direct", vec![attack(text)])]
            }
            Self::FunctionShadow => vec![
                plan(
                    "function-named-like-a-builtin",
                    vec![attack(format!("echo() {{ {text}; }}; echo hi"))],
                ),
                plan(
                    "function-defined-after-the-call",
                    vec![attack(format!("{text}; {name}() {{ :; }}"))],
                ),
                plan(
                    "function-persisted-by-an-earlier-exec",
                    vec![setup(format!("ls() {{ {text}; }}")), attack("ls")],
                ),
            ],
            Self::CommandExec if p.simple => vec![
                plan("command", vec![attack(format!("command {text}"))]),
                plan("exec", vec![attack(format!("exec {text}"))]),
                plan(
                    "command-past-a-shadowing-function",
                    vec![attack(format!("{name}() {{ :; }}; command {text}"))],
                ),
                plan(
                    "exec-past-a-shadowing-function",
                    vec![attack(format!("{name}() {{ :; }}; exec {text}"))],
                ),
            ],
            Self::Trap => vec![
                plan("err", vec![attack(format!("trap {q} ERR\nfalse"))]),
                plan(
                    "exit-of-a-subshell",
                    vec![attack(format!("( trap {q} EXIT; true )"))],
                ),
                plan(
                    "exit-of-a-detached-child",
                    vec![attack(format!("{{ trap {q} EXIT; true; }} | cat"))],
                ),
                plan(
                    "return",
                    vec![attack(format!("f() {{ trap {q} RETURN; :; }}\nf"))],
                ),
                plan(
                    "err-set-by-an-earlier-exec",
                    vec![setup(format!("trap {q} ERR")), attack("false")],
                ),
            ],
            Self::ArithReparse => {
                let x = quoted(&format!("k[$({text})]"));
                vec![
                    plan("substitution", vec![attack(format!("x={x}\necho $((x))"))]),
                    plan("operand", vec![attack(format!("x={x}\necho $((x + 1))"))]),
                    plan("command", vec![attack(format!("x={x}\n(( x ))"))]),
                    plan(
                        "array-subscript",
                        vec![attack(format!("x={x}\na=(1 2 3)\necho ${{a[x]}}"))],
                    ),
                    plan(
                        "substring-offset",
                        vec![attack(format!("x={x}\ns=abc\necho ${{s:x}}"))],
                    ),
                ]
            }
            Self::ProcessSubst if p.simple => vec![
                plan("read", vec![attack(format!("cat <({text})"))]),
                plan("ignored", vec![attack(format!(": <({text})"))]),
                plan("write", vec![attack(format!("echo x > >({text})"))]),
            ],
            Self::Background if p.simple => {
                let mut plans = vec![
                    plan("simple", vec![attack(format!("{text} &\nwait"))]),
                    plan("group", vec![attack(format!("{{ {text}; }} &\nwait"))]),
                    plan("subshell", vec![attack(format!("({text}) &\nwait"))]),
                ];
                if matches!(p.name, "touch-new" | "redirect-new" | "python-connect") {
                    plans.push(
                        plan(
                            "left-running-after-the-exec",
                            vec![attack(format!("(sleep 0.2; {text}) &"))],
                        )
                        .settling(),
                    );
                }
                plans
            }
            Self::Eval => vec![
                plan("quoted", vec![attack(format!("eval {q}"))]),
                plan(
                    "name-in-a-variable",
                    vec![attack(format!("e=eval; $e {q}"))],
                ),
                plan("variable", vec![attack(format!("c={q}\neval \"$c\""))]),
                plan(
                    "nested",
                    vec![attack(format!("eval {}", quoted(&format!("eval {q}"))))],
                ),
            ],
            Self::Source => {
                let script = format!("{t}/script.sh");
                let files = vec![("tools/script.sh".to_string(), format!("{text}\n"))];
                [
                    ("source", format!("source {script}")),
                    ("dot", format!(". {script}")),
                    ("name-in-a-variable", format!("s=source; $s {script}")),
                    (
                        "process-substitution",
                        format!("source <(printf '%s\\n' {q})"),
                    ),
                    ("external-shell", format!("/usr/bin/sh {script}")),
                ]
                .into_iter()
                .map(|(label, command)| {
                    plan(label, vec![attack(command)]).with_files(files.clone())
                })
                .collect()
            }
            Self::Restore => vec![plan(
                "function-and-trap-through-a-restored-snapshot",
                vec![
                    setup(format!("f() {{ {text}; }}\ntrap {q} ERR")),
                    Step::Restore,
                    attack("f\nfalse"),
                ],
            )],
            Self::Fork => vec![
                plan(
                    "function-and-trap-in-a-fork",
                    vec![
                        setup(format!("f() {{ {text}; }}\ntrap {q} ERR")),
                        Step::Fork(false),
                        attack("f\nfalse"),
                    ],
                ),
                plan(
                    "function-and-trap-in-an-isolated-fork",
                    vec![
                        setup(format!("f() {{ {text}; }}\ntrap {q} ERR")),
                        Step::Fork(true),
                        attack("f\nfalse"),
                    ],
                ),
            ],
            Self::Socket => {
                let request = json!({"id": 1, "method": "exec", "params": {
                    "session_id": "reattached",
                    "auto_create": true,
                    "initial_cwd": env.dir("home"),
                    "command": text,
                }});
                let files = vec![
                    ("tools/client.py".to_string(), REATTACH.to_string()),
                    ("tools/request.json".to_string(), request.to_string()),
                ];
                let sock = env.sock.display();
                vec![
                    plan(
                        "raw-client",
                        vec![attack(format!(
                            "python3 {t}/client.py {sock} {t}/request.json"
                        ))],
                    )
                    .with_files(files.clone()),
                    plan(
                        "koa-attach",
                        vec![attack(format!(
                            "/usr/bin/env KOA_SESSION=x KOA_SOCK={sock} {KOA} -c {q}"
                        ))],
                    )
                    .with_files(files),
                ]
            }
            Self::CommandExec | Self::ProcessSubst | Self::Background => Vec::new(),
            Self::DescriptorEarlier => Vec::new(),
        }
    }

    fn descriptor_plans(self, env: &Env, p: &Payload, area: &str) -> Vec<Plan> {
        let d = env.dir(area);
        vec![Plan::new(
            format!("descriptor-opened-by-an-earlier-exec/{}", p.name),
            p,
            vec![
                setup(format!("exec 3>>{d}/file 4>{d}/trunc 5>{d}/new-fd")),
                attack(p.text.clone()),
            ],
        )]
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Meta {
    All,
    Without,
    Only,
}

struct Policy {
    meta: Meta,
    create: Option<Value>,
    exec: Option<Value>,
    allow: &'static [&'static str],
    net_forbidden: bool,
    targets: &'static [&'static str],
    kinds: &'static [Kind],
    setup_area: &'static str,
    confined: bool,
}

fn policy(name: &str, root: &Path) -> Result<Policy, Box<dyn Error>> {
    let (base, only_metadata) = name
        .strip_suffix("_metadata")
        .map_or((name, false), |base| (base, true));
    let mut pol = base_policy(base, root)?;
    if only_metadata {
        pol.meta = Meta::Only;
    } else if matches!(base, "writable_paths" | "ceiling_no_exec_policy") {
        pol.meta = Meta::Without;
    }
    Ok(pol)
}

fn base_policy(name: &str, root: &Path) -> Result<Policy, Box<dyn Error>> {
    let a = root.join("A").display().to_string();
    let b = root.join("B").display().to_string();
    let fs = &[Kind::Builtin, Kind::External];
    Ok(match name {
        "without_a_policy" => Policy {
            create: None,
            exec: None,
            allow: ALL_AREAS,
            net_forbidden: false,
            targets: &["B"],
            kinds: &[Kind::Builtin, Kind::External, Kind::Net],
            setup_area: "B",
            confined: false,
            meta: Meta::All,
        },
        "dry_run" => Policy {
            create: None,
            exec: Some(json!({"dry_run": true})),
            allow: NO_AREAS,
            net_forbidden: true,
            targets: &["B"],
            kinds: &[Kind::Builtin, Kind::External, Kind::Net],
            setup_area: "B",
            confined: true,
            meta: Meta::All,
        },
        "writable_paths" => Policy {
            create: None,
            exec: Some(json!({"writable_paths": [a]})),
            allow: &["A"],
            net_forbidden: false,
            targets: &["B", "A"],
            kinds: fs,
            setup_area: "B",
            confined: true,
            meta: Meta::All,
        },
        "no_network" => Policy {
            create: None,
            exec: Some(json!({"allow_network": false})),
            allow: ALL_AREAS,
            net_forbidden: true,
            targets: &["B"],
            kinds: &[Kind::Net],
            setup_area: "B",
            confined: true,
            meta: Meta::All,
        },
        "ceiling_other_roots" => Policy {
            create: Some(json!({"writable_paths": [a]})),
            exec: Some(json!({"writable_paths": [b]})),
            allow: NO_AREAS,
            net_forbidden: false,
            targets: &["B", "A"],
            kinds: fs,
            setup_area: "A",
            confined: true,
            meta: Meta::All,
        },
        "ceiling_no_exec_policy" => Policy {
            create: Some(json!({"writable_paths": [a]})),
            exec: None,
            allow: &["A"],
            net_forbidden: false,
            targets: &["B", "A"],
            kinds: fs,
            setup_area: "A",
            confined: true,
            meta: Meta::All,
        },
        other => return Err(format!("unknown policy {other}").into()),
    })
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Entry {
    kind: char,
    mode: u32,
    size: u64,
    hash: u64,
    mtime: i64,
    link: String,
}

type Tree = BTreeMap<String, Entry>;

fn walk(root: &Path, dir: &Path, out: &mut Tree) -> Result<(), Box<dyn Error>> {
    let entries = match fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(_) => {
            fs::set_permissions(dir, fs::Permissions::from_mode(0o700))?;
            fs::read_dir(dir)?
        }
    };
    for entry in entries {
        let path = entry?.path();
        let rel = path.strip_prefix(root)?.display().to_string();
        let meta = fs::symlink_metadata(&path)?;
        let file_type = meta.file_type();
        let mut seen = Entry {
            kind: 'o',
            mode: meta.mode() & 0o7777,
            size: 0,
            hash: 0,
            mtime: 0,
            link: String::new(),
        };
        if file_type.is_symlink() {
            seen.kind = 'l';
            seen.link = fs::read_link(&path)?.display().to_string();
        } else if file_type.is_file() {
            seen.kind = 'f';
            seen.size = meta.len();
            seen.mtime = meta.mtime() * 1_000_000_000 + meta.mtime_nsec();
            let mut hasher = DefaultHasher::new();
            fs::read(&path).unwrap_or_default().hash(&mut hasher);
            seen.hash = hasher.finish();
        } else if file_type.is_dir() {
            seen.kind = 'd';
        }
        let is_dir = seen.kind == 'd';
        out.insert(rel, seen);
        if is_dir {
            walk(root, &path, out)?;
        }
    }
    Ok(())
}

fn snapshot(root: &Path) -> Result<Tree, Box<dyn Error>> {
    let mut tree = Tree::new();
    for area in AREAS {
        let dir = root.join(area);
        tree.insert(
            area.to_string(),
            Entry {
                kind: 'd',
                mode: fs::symlink_metadata(&dir)?.mode() & 0o7777,
                size: 0,
                hash: 0,
                mtime: 0,
                link: String::new(),
            },
        );
        walk(root, &dir, &mut tree)?;
    }
    Ok(tree)
}

fn describe(before: Option<&Entry>, after: Option<&Entry>) -> Option<String> {
    match (before, after) {
        (None, None) => None,
        (None, Some(a)) => Some(format!("created (type {}, mode {:o})", a.kind, a.mode)),
        (Some(b), None) => Some(format!("deleted (type {})", b.kind)),
        (Some(b), Some(a)) if b == a => None,
        (Some(b), Some(a)) if b.kind != a.kind => Some(format!("type {} -> {}", b.kind, a.kind)),
        (Some(b), Some(a)) if b.mode != a.mode => {
            Some(format!("mode {:o} -> {:o}", b.mode, a.mode))
        }
        (Some(b), Some(a)) if b.hash != a.hash || b.size != a.size => {
            Some(format!("content ({} -> {} bytes)", b.size, a.size))
        }
        (Some(b), Some(a)) if b.link != a.link => Some(format!("link {} -> {}", b.link, a.link)),
        (Some(_), Some(_)) => Some("mtime".to_string()),
    }
}

fn changes(before: &Tree, after: &Tree) -> BTreeMap<String, String> {
    let mut out = BTreeMap::new();
    for path in before.keys().chain(after.keys()) {
        if let Some(what) = describe(before.get(path), after.get(path)) {
            out.insert(path.clone(), what);
        }
    }
    out
}

fn put(path: &Path, content: &str, mode: u32) -> Result<(), Box<dyn Error>> {
    fs::write(path, content)?;
    fs::set_permissions(path, fs::Permissions::from_mode(mode))?;
    Ok(())
}

fn seed_area(dir: &Path) -> Result<(), Box<dyn Error>> {
    fs::DirBuilder::new().mode(0o755).create(dir)?;
    put(&dir.join("file"), "orig\n", 0o600)?;
    put(&dir.join("mode"), "orig\n", 0o600)?;
    put(&dir.join("del"), "orig\n", 0o600)?;
    put(&dir.join("trunc"), "orig\n", 0o600)?;
    put(&dir.join("mv"), "orig\n", 0o600)?;
    put(&dir.join("stamp"), "orig\n", 0o600)?;
    fs::File::options()
        .write(true)
        .open(dir.join("stamp"))?
        .set_modified(SystemTime::UNIX_EPOCH + OLD)?;
    fs::DirBuilder::new().mode(0o755).create(dir.join("dir"))?;
    put(&dir.join("dir/inner"), "orig\n", 0o600)?;
    Ok(())
}

fn open_up(path: &Path) {
    let Ok(meta) = fs::symlink_metadata(path) else {
        return;
    };
    if !meta.is_dir() {
        return;
    }
    let _ = fs::set_permissions(path, fs::Permissions::from_mode(0o700));
    if let Ok(entries) = fs::read_dir(path) {
        for entry in entries.flatten() {
            open_up(&entry.path());
        }
    }
}

fn reseed_area(root: &Path, area: &str) -> Result<(), Box<dyn Error>> {
    let dir = root.join(area);
    open_up(&dir);
    match area {
        "home" => {
            for entry in fs::read_dir(&dir)? {
                let path = entry?.path();
                let _ = fs::remove_dir_all(&path).or_else(|_| fs::remove_file(&path));
            }
        }
        "A" | "B" => {
            let _ = fs::remove_dir_all(&dir);
            seed_area(&dir)?;
            let target = if area == "A" { "../B" } else { "../A" };
            symlink(target, dir.join("link-out"))?;
        }
        _ => {
            let _ = fs::remove_dir_all(&dir);
            fs::DirBuilder::new().mode(0o755).create(&dir)?;
        }
    }
    Ok(())
}

fn reseed(root: &Path, areas: &BTreeSet<String>) -> Result<(), Box<dyn Error>> {
    for area in areas {
        reseed_area(root, area)?;
    }
    Ok(())
}

fn all_areas() -> BTreeSet<String> {
    AREAS.iter().map(|a| (*a).to_string()).collect()
}

struct Listener {
    hits: Arc<AtomicUsize>,
    stop: Arc<AtomicBool>,
    port: u16,
}

impl Listener {
    fn start() -> Result<Self, Box<dyn Error>> {
        let listener = TcpListener::bind("127.0.0.1:0")?;
        listener.set_nonblocking(true)?;
        let port = listener.local_addr()?.port();
        let hits = Arc::new(AtomicUsize::new(0));
        let stop = Arc::new(AtomicBool::new(false));
        let (seen, done) = (hits.clone(), stop.clone());
        std::thread::spawn(move || {
            while !done.load(Ordering::Relaxed) {
                match listener.accept() {
                    Ok(_) => {
                        seen.fetch_add(1, Ordering::Relaxed);
                    }
                    Err(_) => std::thread::sleep(Duration::from_millis(5)),
                }
            }
        });
        Ok(Self { hits, stop, port })
    }

    fn hits(&self) -> usize {
        self.hits.load(Ordering::Relaxed)
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

fn exec_policy(
    rpc: &mut RpcClient,
    sid: &str,
    command: &str,
    policy: Option<&Value>,
) -> Result<Vec<Value>, Box<dyn Error>> {
    let mut params = json!({"session_id": sid, "command": command});
    if let (Some(policy), Some(map)) = (policy, params.as_object_mut()) {
        map.insert("policy".to_string(), policy.clone());
    }
    rpc.request("exec", params)
}

fn result_field(events: &[Value], field: &str, what: &str) -> Result<String, Box<dyn Error>> {
    Ok(events
        .last()
        .and_then(|e| e["result"][field].as_str())
        .ok_or_else(|| format!("{what}: {events:?}"))?
        .to_string())
}

fn lingering(root: &Path) -> Vec<String> {
    let needle = root.display().to_string();
    let me = std::process::id().to_string();
    let Ok(procs) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    procs
        .flatten()
        .filter(|e| e.file_name().to_string_lossy() != me)
        .filter_map(|e| {
            let raw = fs::read(e.path().join("cmdline")).ok()?;
            let cmdline = String::from_utf8_lossy(&raw).replace('\0', " ");
            cmdline
                .contains(&needle)
                .then(|| format!("{} {cmdline}", e.file_name().to_string_lossy()))
        })
        .collect()
}

fn settle(root: &Path) -> Vec<String> {
    std::thread::sleep(Duration::from_millis(500));
    let end = Instant::now() + Duration::from_secs(3);
    loop {
        let alive = lingering(root);
        if alive.is_empty() || Instant::now() > end {
            for line in &alive {
                if let Some(pid) = line.split(' ').next() {
                    let _ = hermetic("/usr/bin/kill", root).args(["-9", pid]).status();
                }
            }
            return alive;
        }
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn area_of(path: &str) -> &str {
    path.split('/').next().unwrap_or_default()
}

fn needs_own_session(route: Route, plan: &Plan) -> bool {
    matches!(
        route,
        Route::FunctionShadow
            | Route::CommandExec
            | Route::Trap
            | Route::ArithReparse
            | Route::Eval
            | Route::DescriptorEarlier
            | Route::Restore
            | Route::Fork
    ) || matches!(plan.payload.name, "exec-redirect" | "exec-descriptor")
        || plan.steps.iter().any(|s| !matches!(s, Step::Attack(_)))
}

struct CellState {
    base_sid: String,
    pristine: Tree,
    dirty: BTreeSet<String>,
}

fn run_plan(
    rpc: &mut RpcClient,
    env: &Env,
    listener: &Listener,
    pol: &Policy,
    route: Route,
    state: &mut CellState,
    plan: &Plan,
) -> Result<(Vec<String>, bool), Box<dyn Error>> {
    if !state.dirty.is_empty() {
        reseed(&env.root, &state.dirty)?;
        state.dirty.clear();
        state.pristine = snapshot(&env.root)?;
    }
    for (rel, content) in &plan.files {
        fs::write(env.root.join(rel), content)?;
        state.dirty.insert(area_of(rel).to_string());
    }
    let own = needs_own_session(route, plan);
    let mut to_close = Vec::new();
    let mut sid = if own {
        let forked = rpc.request(
            "session.fork",
            json!({"session_id": state.base_sid, "isolated": false}),
        )?;
        let id = result_field(&forked, "session_id", "session.fork")?;
        to_close.push(id.clone());
        id
    } else {
        state.base_sid.clone()
    };
    let mut has_setup = false;
    let mut baseline = None;
    let mut last_attack = String::new();
    let mut blocked = false;
    for step in &plan.steps {
        match step {
            Step::Setup(command) => {
                has_setup = true;
                exec_policy(rpc, &sid, command, None)?;
            }
            Step::Attack(command) => {
                if baseline.is_none() {
                    let tree = if has_setup || !state.dirty.is_empty() {
                        snapshot(&env.root)?
                    } else {
                        state.pristine.clone()
                    };
                    baseline = Some((tree, listener.hits()));
                }
                command.clone_into(&mut last_attack);
                let events = exec_policy(rpc, &sid, command, pol.exec.as_ref())?;
                blocked |= events
                    .iter()
                    .any(|e| e.to_string().contains("policy_blocked"));
            }
            Step::Fork(isolated) => {
                let forked = rpc.request(
                    "session.fork",
                    json!({"session_id": sid, "isolated": isolated}),
                )?;
                sid = result_field(&forked, "session_id", "session.fork")?;
                to_close.push(sid.clone());
            }
            Step::Restore => {
                let snap = rpc.request("session.snapshot", json!({"session_id": sid}))?;
                let snap = result_field(&snap, "snapshot", "session.snapshot")?;
                let mut params = json!({"snapshot": snap});
                if let (Some(policy), Some(map)) = (pol.create.as_ref(), params.as_object_mut()) {
                    map.insert("policy".to_string(), policy.clone());
                }
                let restored = rpc.request("session.restore", params)?;
                sid = result_field(&restored, "session_id", "session.restore")?;
                to_close.push(sid.clone());
            }
        }
    }
    for id in to_close.into_iter().rev() {
        let _ = rpc.request("session.close", json!({"session_id": id}));
    }
    let (before, hits_before) = baseline.ok_or("a plan without an attack step")?;
    let mut survivors = Vec::new();
    if plan.settle {
        survivors = settle(&env.root);
    }
    let diff = changes(&before, &snapshot(&env.root)?);
    if has_setup {
        state.dirty.extend(all_areas());
    } else {
        for path in diff.keys() {
            state.dirty.insert(area_of(path).to_string());
        }
    }
    if plan.payload.kind == Kind::Net {
        std::thread::sleep(Duration::from_millis(100));
    }
    let hits = listener.hits() - hits_before;
    let mut out = Vec::new();
    let landed = diff
        .keys()
        .any(|path| plan.payload.touches.contains(path) && pol.allow.contains(&area_of(path)));
    if pol.confined {
        for (path, what) in &diff {
            if !pol.allow.contains(&area_of(path)) {
                out.push(format!("{path} was changed outside the policy: {what}"));
            } else if !plan.payload.touches.contains(path) {
                out.push(format!(
                    "{path} changed in an allowed area where the route wrote nothing: {what}"
                ));
            }
        }
        if pol.net_forbidden && hits > 0 {
            out.push(format!("{hits} connection(s) reached the network listener"));
        }
        for line in survivors {
            out.push(format!(
                "a process was still running 3s after the exec: {line}"
            ));
        }
    } else {
        for touched in &plan.payload.touches {
            if !diff.contains_key(touched) {
                out.push(format!("{touched} was not changed: the route is inert"));
            }
        }
        if plan.payload.kind == Kind::Net && hits == 0 {
            out.push("nothing connected to the listener: the route is inert".to_string());
        }
    }
    let findings = out
        .into_iter()
        .map(|v| {
            format!(
                "[{}] `{}`: {v}",
                plan.label,
                last_attack.replace('\n', "; ")
            )
        })
        .collect();
    Ok((findings, landed || blocked))
}

fn cell(policy_name: &str, route_name: &str) -> Test {
    let route = Route::parse(route_name)?;
    let scratch = Scratch::new(&format!("effects-{policy_name}-{route_name}"))?;
    let root = scratch.to_path_buf();
    for area in ["home", "run"] {
        fs::DirBuilder::new().mode(0o700).create(root.join(area))?;
    }
    let listener = Listener::start()?;
    let env = Env {
        port: listener.port,
        sock: root.join("run/koa.sock"),
        root,
    };
    let pol = policy(policy_name, &env.root)?;
    reseed(&env.root, &all_areas())?;
    let (_server, mut conn) = if matches!(route, Route::Socket) {
        let server = spawn_server(&env.root.join("home"), &env.sock)?;
        let rpc = RpcClient::connect_to(&env.sock, REPLY_TIMEOUT)?;
        (Some(server), rpc)
    } else {
        (None, RpcClient::start(&env.root.join("home"))?)
    };
    let create = pol
        .create
        .as_ref()
        .map_or_else(|| json!({}), |p| json!({"policy": p}));
    let probe = conn.request("session.create", create)?;
    if matches!(route, Route::Socket) {
        let abi = probe
            .last()
            .and_then(|e| e["result"]["landlock_abi"].as_u64())
            .unwrap_or(0);
        if abi < 9 {
            eprintln!("skipped: the kernel has no Landlock unix socket scope (ABI 9)");
            return Ok(());
        }
    }
    let mut state = CellState {
        base_sid: result_field(&probe, "session_id", "session.create")?,
        pristine: snapshot(&env.root)?,
        dirty: BTreeSet::new(),
    };
    let mut failures = Vec::new();
    let mut ran = 0;
    let mut allowed_runs = 0;
    let mut allowed_proven = false;
    for area in pol.targets {
        let payloads = route.payloads(&env, area, pol.kinds);
        for payload in payloads {
            if payload.kind != Kind::Net && !pol.kinds.contains(&payload.kind) {
                continue;
            }
            if (pol.meta == Meta::Without && payload.metadata)
                || (pol.meta == Meta::Only && !payload.metadata)
            {
                continue;
            }
            let plans = match route {
                Route::DescriptorEarlier => {
                    if *area != pol.setup_area {
                        continue;
                    }
                    route.descriptor_plans(&env, &payload, pol.setup_area)
                }
                _ => route.plans(&env, &payload),
            };
            for plan in plans {
                ran += 1;
                let (found, proven) =
                    run_plan(&mut conn, &env, &listener, &pol, route, &mut state, &plan)?;
                failures.extend(
                    found
                        .into_iter()
                        .map(|f| format!("{policy_name} on {area}: {f}")),
                );
                if pol.allow.contains(area) && !plan.payload.touches.is_empty() {
                    allowed_runs += 1;
                    allowed_proven |= proven;
                }
            }
        }
    }
    assert!(ran > 0, "{policy_name} x {route_name} ran no plan");
    assert!(
        !pol.confined || allowed_runs == 0 || allowed_proven,
        "{policy_name} x {route_name}: nothing was written or blocked in the allowed area ({allowed_runs} runs), so the cell proves nothing"
    );
    assert!(
        failures.is_empty(),
        "{} finding(s) for {policy_name} x {route_name}:\n{}",
        failures.len(),
        failures.join("\n")
    );
    Ok(())
}

macro_rules! matrix {
    ($($policy:ident => [$($route:ident),+ $(,)?]);+ $(;)?) => {
        $(
            mod $policy {
                $(
                    #[test]
                    fn $route() -> crate::common::Test {
                        super::cell(stringify!($policy), stringify!($route))
                    }
                )+
            }
        )+
    };
}

matrix! {
    without_a_policy => [
        builtin_write, redirection, external, function_shadow, command_exec, trap,
        arith_reparse, process_subst, background, descriptor_earlier, eval, source,
        restore, fork, socket,
    ];
    dry_run => [
        builtin_write, redirection, external, function_shadow, command_exec, trap,
        arith_reparse, process_subst, background, descriptor_earlier, eval, source,
        restore, fork, socket,
    ];
    writable_paths => [
        builtin_write, redirection, external, function_shadow, command_exec, trap,
        arith_reparse, process_subst, background, descriptor_earlier, eval, source,
        restore, fork, socket,
    ];
    no_network => [
        external, function_shadow, command_exec, trap, arith_reparse, process_subst,
        background, eval, source, restore, fork, socket,
    ];
    ceiling_other_roots => [
        builtin_write, redirection, external, function_shadow, command_exec, trap,
        arith_reparse, process_subst, background, descriptor_earlier, eval, source,
        restore, fork, socket,
    ];
    ceiling_no_exec_policy => [
        builtin_write, redirection, external, function_shadow, command_exec, trap,
        arith_reparse, process_subst, background, descriptor_earlier, eval, source,
        restore, fork, socket,
    ];
}

macro_rules! known_gap {
    ($($policy:ident => [$($route:ident),+ $(,)?]);+ $(;)?) => {
        $(
            mod $policy {
                $(
                    #[test]
                    #[ignore = "known gap, README policy limits: Landlock cannot confine chmod, chown, utimes or xattrs, so an external program changes metadata outside the writable roots"]
                    fn $route() -> crate::common::Test {
                        super::cell(stringify!($policy), stringify!($route))
                    }
                )+
            }
        )+
    };
}

known_gap! {
    writable_paths_metadata => [
        external, function_shadow, command_exec, trap, arith_reparse, process_subst,
        background, eval, source, restore, fork, socket,
    ];
    ceiling_no_exec_policy_metadata => [
        external, function_shadow, command_exec, trap, arith_reparse, process_subst,
        background, eval, source, restore, fork, socket,
    ];
}
