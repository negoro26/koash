#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::error::Error;
use std::path::PathBuf;
use std::sync::mpsc::channel;

use shell_builtins::BUILTINS;
use shell_core::Chunk;
use shell_core::Session;
use shell_core::exec::{Base, run_program};
use shell_core::value::Status;

type Test = Result<(), Box<dyn Error>>;

struct Ran {
    stdout: String,
    status: Status,
}

struct Scratch(PathBuf);

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn scratch(label: &str) -> Result<Scratch, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("koa-session-{}-{label}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(Scratch(dir))
}

fn session(dir: &Scratch) -> Result<Session, Box<dyn Error>> {
    let mut session = Session::new(false)?;
    session.cwd = dir.0.clone().into();
    Ok(session)
}

fn run(session: &mut Session, script: &str) -> Result<Ran, Box<dyn Error>> {
    let (tx, rx) = channel();
    let status = run_program(
        session,
        &shell_syntax::parse(script)?,
        &Base::capture(tx),
        &BUILTINS,
    );
    let stdout = rx
        .try_iter()
        .filter_map(|chunk| match chunk {
            Chunk::Stdout(bytes) => Some(String::from_utf8_lossy(&bytes).into_owned()),
            _ => None,
        })
        .collect();
    Ok(Ran { stdout, status })
}

#[test]
fn a_descriptor_opened_by_exec_survives_into_the_next_run_and_reaches_externals() -> Test {
    let dir = scratch("exec-persist")?;
    let mut s = session(&dir)?;
    run(&mut s, "exec 5>kept")?;
    let ran = run(&mut s, "/bin/sh -c 'echo from-child >&5'")?;
    assert_eq!(ran.status, Status::OK);
    assert_eq!(std::fs::read_to_string(dir.0.join("kept"))?, "from-child\n");
    Ok(())
}

#[test]
fn a_scope_restores_everything_it_changed_and_hands_back_the_status() -> Test {
    let dir = scratch("scope")?;
    let other = scratch("scope-other")?;
    let mut s = session(&dir)?;
    s.vars.set_positional(vec!["p1".into(), "p2".into()]);
    run(&mut s, "kept=before")?;
    let status = s.scoped(|inner| {
        inner.cwd = other.0.clone().into();
        inner.options.noglob = true;
        inner.vars.set_positional(Vec::new());
        inner.aliases.insert("ll".into(), "ls -l".into());
        let _ = run(inner, "kept=changed; fresh=new; exec 7>/dev/null");
        Status::from_code(3)
    });
    assert_eq!(status, Status::from_code(3));
    assert_eq!(s.last_status, Status::from_code(3));
    assert_eq!(*s.cwd, *dir.0);
    assert!(!s.options.noglob && s.aliases.is_empty());
    assert_eq!(s.vars.positional(), ["p1", "p2"]);
    assert_eq!(s.vars.get_scalar("kept"), Some("before"));
    assert_eq!(s.vars.get_scalar("fresh"), None);
    assert!(
        !s.fds.is_open(7),
        "a descriptor opened inside must be closed"
    );
    Ok(())
}

#[test]
fn exit_inside_a_scope_stops_at_its_boundary() -> Test {
    let dir = scratch("scope-exit")?;
    let mut s = session(&dir)?;
    let status =
        s.scoped(|inner| run(inner, "exit 3").map_or(Status::from_code(-1), |ran| ran.status));
    assert_eq!((status, s.exit_requested()), (Status::from_code(3), None));
    assert_eq!(run(&mut s, "echo $?")?.stdout, "3\n");
    Ok(())
}

#[test]
fn the_kill_switch_interrupts_a_long_command_list() -> Test {
    let dir = scratch("kill")?;
    let mut s = session(&dir)?;
    let kill = s.kill.clone();
    let killer = std::thread::spawn(move || {
        std::thread::sleep(std::time::Duration::from_millis(300));
        kill.kill();
    });
    let started = std::time::Instant::now();
    let ran = run(&mut s, &"/bin/sleep 0.05\n".repeat(400))?;
    killer.join().map_err(|_| "killer thread panicked")?;
    assert_eq!(ran.status, Status::KILLED);
    assert!(started.elapsed() < std::time::Duration::from_secs(10));
    Ok(())
}
