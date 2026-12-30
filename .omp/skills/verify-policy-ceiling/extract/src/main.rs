use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Stdio;

use shell_core::sys::exec::{ChildGroup, ExternalSpec, spawn_external};
use shell_core::{Confinement, ForkImage, SandboxPolicy, Session, WriteAccess, probe_landlock_abi};

const DIRS: [&str; 2] = ["a", "a/b"];
const TARGETS: [&str; 3] = ["a", "a/b", "o"];
const POLICIES: usize = 20;
const READ_ONLY: usize = 16;
const NO_REQUEST: usize = 20;
const BAD_REQUEST: usize = 21;
const REQUESTS: usize = 22;
const MAX_ABI: i32 = 11;
const ERR: i32 = -1;
const NONE: i32 = -2;

fn policy(root: &Path, code: usize) -> SandboxPolicy {
    SandboxPolicy {
        allow_network: code & 1 != 0,
        dry_run: code & 2 != 0,
        write_access: match code & !3 {
            0 => WriteAccess::Unrestricted,
            READ_ONLY => WriteAccess::ReadOnly,
            _ => WriteAccess::Roots(
                DIRS.iter()
                    .enumerate()
                    .filter(|(i, _)| code & (4 << i) != 0)
                    .map(|(_, d)| root.join(d))
                    .collect(),
            ),
        },
    }
}

fn request(root: &Path, code: usize) -> Option<SandboxPolicy> {
    match code {
        NO_REQUEST => None,
        BAD_REQUEST => Some(SandboxPolicy {
            write_access: vec![root.join("gone")].into(),
            ..SandboxPolicy::default()
        }),
        _ => Some(policy(root, code)),
    }
}

fn encode(root: &Path, p: &SandboxPolicy) -> i32 {
    let mut code = 0;
    if p.allow_network {
        code |= 1;
    }
    if p.dry_run {
        code |= 2;
    }
    if p.write_access == WriteAccess::ReadOnly {
        code |= READ_ONLY as i32;
    }
    for path in p.write_access.roots().unwrap_or_default() {
        let rel = path
            .strip_prefix(root)
            .unwrap_or_else(|_| panic!("policy path {} escaped the scratch tree", path.display()));
        let at = DIRS
            .iter()
            .position(|d| Path::new(d) == rel)
            .unwrap_or_else(|| panic!("policy path {} is not a modelled directory", rel.display()));
        code |= 4 << at;
    }
    code
}

fn pinned(root: &Path, ceiling: usize) -> Session {
    let mut session = Session::new(false).expect("session");
    session.set_ceiling(
        Confinement::pin(&policy(root, ceiling), session.origin())
            .expect("a ceiling made of existing directories pins"),
    );
    session
}

fn ceiling_of(root: &Path, session: &mut Session) -> i32 {
    session.end_exec();
    encode(root, session.sandbox())
}

fn row(values: impl IntoIterator<Item = String>) -> String {
    format!("<<{}>>", values.into_iter().collect::<Vec<_>>().join(", "))
}

fn table(rows: impl IntoIterator<Item = String>) -> String {
    let rows: Vec<String> = rows.into_iter().map(|r| format!("  {r}")).collect();
    format!("<<\n{}\n>>", rows.join(",\n"))
}

fn tables() {
    let scratch = std::env::temp_dir().join(format!("ceiling-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    for dir in ["a/b", "o"] {
        std::fs::create_dir_all(scratch.join(dir)).expect("scratch tree");
    }
    let root: PathBuf = scratch.canonicalize().expect("canonical scratch root");
    std::env::set_current_dir(&root).expect("scratch cwd");

    let pin = table((0..REQUESTS).map(|r| {
        if r == NO_REQUEST {
            return NONE.to_string();
        }
        let mut session = Session::new(false).expect("session");
        let wanted = request(&root, r).expect("a pinned request");
        match Confinement::pin(&wanted, session.origin()) {
            Ok(ceiling) => {
                session.set_ceiling(ceiling);
                encode(&root, session.sandbox()).to_string()
            }
            Err(_) => ERR.to_string(),
        }
    }));

    let narrow = table((0..POLICIES).map(|c| {
        row((0..REQUESTS).map(|r| {
            let mut session = pinned(&root, c);
            let wanted = request(&root, r);
            match session.admit_policy(wanted.as_ref(), |_, _| None) {
                Ok(()) => encode(&root, session.sandbox()).to_string(),
                Err(_) => ERR.to_string(),
            }
        }))
    }));

    let fork = |isolated: bool| {
        table((0..POLICIES).map(|c| {
            let image = pinned(&root, c).fork_image(isolated);
            let bytes = serde_json::to_vec(&image).expect("a fork image serializes");
            let received: ForkImage =
                serde_json::from_slice(&bytes).expect("a fork image deserializes");
            let ceiling =
                Confinement::pin(&policy(&root, c), received.origin()).expect("fork ceiling pins");
            let mut child = Session::from_fork_image(received, ceiling);
            let sandbox = encode(&root, child.sandbox());
            let ceiling = ceiling_of(&root, &mut child);
            row([ceiling.to_string(), sandbox.to_string()])
        }))
    };

    let restricted = row((0..POLICIES).map(|p| {
        pinned(&root, p)
            .sandbox()
            .restricted()
            .to_string()
            .to_uppercase()
    }));

    let permits = table((0..POLICIES).map(|p| {
        let session = pinned(&root, p);
        row(TARGETS.iter().map(|t| {
            session
                .sandbox()
                .permits_write(&root.join(t).join("file"))
                .to_string()
                .to_uppercase()
        }))
    }));

    let gates = table((0..POLICIES).map(|p| {
        let mut session = pinned(&root, p);
        let gate = session.gate().expect("a gate over existing roots opens");
        row(TARGETS.iter().map(|t| {
            gate.at(&root.join(t).join("file"))
                .is_ok()
                .to_string()
                .to_uppercase()
        }))
    }));

    let enforce = table((0..=MAX_ABI).map(|abi| {
        row((0..POLICIES).map(|p| {
            policy(&root, p)
                .enforceable_at(Some(abi))
                .is_ok()
                .to_string()
                .to_uppercase()
        }))
    }));

    let mut out = String::new();
    let _ = writeln!(
        out,
        "------------------------------ MODULE RealKernel ------------------------------"
    );
    let _ = writeln!(
        out,
        "\\* Generated by extract/ from the real shell-core. Do not edit; run.py regenerates it."
    );
    let _ = writeln!(out, "EXTENDS Integers, Sequences\n");
    let _ = writeln!(
        out,
        "\\* Pin[r+1]: ceiling after Confinement::pin(request r); -1 = refused, -2 = r is no policy (confine skips the pin)."
    );
    let _ = writeln!(out, "PinTab == {pin}\n");
    let _ = writeln!(
        out,
        "\\* Narrow[c+1][r+1]: Session::sandbox after Confinement::pin(c) then admit_policy(r); -1 = refused."
    );
    let _ = writeln!(out, "NarrowTab == {narrow}\n");
    let _ = writeln!(
        out,
        "\\* ForkDetached[c+1] = <<child ceiling, child sandbox>> for Session::fork_image(false) sent through serde and Session::from_fork_image."
    );
    let _ = writeln!(out, "ForkDetachedTab == {}\n", fork(false));
    let _ = writeln!(
        out,
        "\\* ForkIsolated[c+1] likewise for Session::fork_image(true)."
    );
    let _ = writeln!(out, "ForkIsolatedTab == {}\n", fork(true));
    let _ = writeln!(out, "\\* Restricted[p+1]: SandboxPolicy::restricted().");
    let _ = writeln!(out, "RestrictedTab == {restricted}\n");
    let _ = writeln!(
        out,
        "\\* Permits[p+1][t+1]: SandboxPolicy::permits_write for targets a, a/b, o."
    );
    let _ = writeln!(out, "PermitsTab == {permits}\n");
    let _ = writeln!(
        out,
        "\\* Gate[p+1][t+1]: Gate::at, the openat2 write path of the builtins, from Session::gate for targets a, a/b, o."
    );
    let _ = writeln!(out, "GateTab == {gates}\n");
    let _ = writeln!(
        out,
        "\\* Enforce[abi+1][p+1]: SandboxPolicy::enforceable_at(Some(abi)) is Ok."
    );
    let _ = writeln!(out, "EnforceTab == {enforce}\n");
    let _ = writeln!(
        out,
        "================================================================================"
    );
    print!("{out}");
    let _ = std::fs::remove_dir_all(&scratch);
}

fn child(args: &[String]) -> ! {
    let outcome = match args[0].as_str() {
        "write" => std::fs::File::create(&args[1]).map(|_| ()),
        "unix" => std::os::unix::net::UnixStream::connect(&args[1]).map(|_| ()),
        "tcp" => std::net::TcpStream::connect(&args[1]).map(|_| ()),
        other => panic!("unknown child mode {other}"),
    };
    std::process::exit(match outcome {
        Ok(()) => 0,
        Err(e) => e.raw_os_error().unwrap_or(1),
    });
}

enum Ran {
    Exit(i32),
    Refused,
}

fn confined_run(policy: &SandboxPolicy, mode: &str, target: &str) -> Ran {
    let mut session = Session::new(false).expect("session");
    session.set_ceiling(Confinement::pin(policy, session.origin()).expect("probe policy pins"));
    let exe = std::env::current_exe()
        .expect("own path")
        .to_string_lossy()
        .into_owned();
    let argv = [
        exe,
        "child".to_string(),
        mode.to_string(),
        target.to_string(),
    ];
    let env = [];
    let spec = ExternalSpec {
        argv: &argv,
        env: &env,
        stdin: Stdio::null(),
        stdout: Stdio::null(),
        stderr: Stdio::null(),
        extra_fds: Vec::new(),
        group: ChildGroup::Shared,
        claim_terminal: false,
        ignore_interrupts: false,
        koa_child: false,
        exec_options: None,
    };
    match spawn_external(&mut session, spec) {
        Ok(mut child) => Ran::Exit(child.wait().expect("probe child").code().unwrap_or(-1)),
        Err(_) => Ran::Refused,
    }
}

fn exits(ran: &Ran) -> i32 {
    match ran {
        Ran::Exit(code) => *code,
        Ran::Refused => panic!("a baseline child was refused"),
    }
}

fn verdict(blocked: Option<bool>) -> &'static str {
    match blocked {
        Some(true) => "true",
        Some(false) => "false",
        None => "refused",
    }
}

fn probe() {
    let scratch = std::env::temp_dir().join(format!("ceiling-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&scratch);
    for dir in ["a", "o"] {
        std::fs::create_dir_all(scratch.join(dir)).expect("scratch tree");
    }
    let root = scratch.canonicalize().expect("canonical scratch root");
    let sock = root.join("o/sock");
    let _unix = std::os::unix::net::UnixListener::bind(&sock).expect("unix listener");
    let tcp = std::net::TcpListener::bind("127.0.0.1:0").expect("tcp listener");
    let addr = tcp.local_addr().expect("tcp address").to_string();
    let open = SandboxPolicy::default();
    let writes = SandboxPolicy {
        write_access: vec![root.join("a")].into(),
        ..SandboxPolicy::default()
    };
    let no_net = SandboxPolicy {
        allow_network: false,
        ..SandboxPolicy::default()
    };
    let dry = SandboxPolicy {
        dry_run: true,
        ..SandboxPolicy::default()
    };
    let inside = root.join("a/f").to_string_lossy().into_owned();
    let outside = root.join("o/f").to_string_lossy().into_owned();
    let sock = sock.to_string_lossy().into_owned();

    assert_eq!(
        exits(&confined_run(&open, "write", &outside)),
        0,
        "baseline: an unrestricted child writes"
    );
    assert_eq!(
        exits(&confined_run(&open, "tcp", &addr)),
        0,
        "baseline: an unrestricted child connects to TCP"
    );
    assert_eq!(
        exits(&confined_run(&open, "unix", &sock)),
        0,
        "baseline: an unrestricted child connects to a unix socket"
    );
    let abi = probe_landlock_abi().unwrap_or(0);
    let fs = match (
        confined_run(&writes, "write", &inside),
        confined_run(&writes, "write", &outside),
    ) {
        (Ran::Exit(inside), Ran::Exit(outside)) => Some(inside == 0 && outside != 0),
        _ => None,
    };
    let net = match confined_run(&no_net, "tcp", &addr) {
        Ran::Exit(code) => Some(code != 0),
        Ran::Refused => None,
    };
    let unix = match confined_run(&writes, "unix", &sock) {
        Ran::Exit(code) => Some(code != 0),
        Ran::Refused => None,
    };
    let dry_spawn = matches!(confined_run(&dry, "write", &outside), Ran::Refused);
    println!("abi={abi}");
    println!("fs_confined={}", verdict(fs));
    println!("net_confined={}", verdict(net));
    println!("sock_scoped={}", verdict(unix));
    println!("dry_refuses_external={dry_spawn}");
    let _ = std::fs::remove_dir_all(&scratch);
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("child") => child(&args[1..]),
        Some("probe") => probe(),
        Some("tables") => tables(),
        _ => panic!("usage: ceiling-extract tables|probe"),
    }
}
