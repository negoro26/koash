use std::fs::File;
use std::io::Write;
use std::os::fd::OwnedFd;
use std::os::unix::net::UnixStream;
use std::os::unix::process::CommandExt;
use std::process::{Child, Stdio};
use std::time::{Duration, Instant};

use crate::common::{KOA, Scratch, Test, children_of, hermetic, kill};

fn alive(pid: u32) -> bool {
    std::path::Path::new(&format!("/proc/{pid}")).exists()
}

fn body_of(supervisor: u32) -> Option<u32> {
    children_of(supervisor).ok()?.into_iter().find(|pid| {
        std::fs::read_to_string(format!("/proc/{pid}/cmdline"))
            .is_ok_and(|cmdline| cmdline.contains("worker-body"))
    })
}

fn grace_probe(supervisor: u32, gate: &mut File) -> Result<(), String> {
    let start = Instant::now();
    let mut body = None;
    while start.elapsed() < Duration::from_secs(2) {
        body = body_of(supervisor);
        if body.is_some() {
            break;
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let body = body.ok_or("the supervisor never started its body")?;
    let storm_start = Instant::now();
    let mut first_kill: Option<Instant> = None;
    while storm_start.elapsed() < Duration::from_secs(4) {
        let _ = gate.write_all(b"K");
        let _ = gate.flush();
        first_kill.get_or_insert(Instant::now());
        std::thread::sleep(Duration::from_millis(300));
    }
    let deadline = first_kill.ok_or("no KILL byte landed")? + Duration::from_secs(3);
    while Instant::now() < deadline && alive(body) {
        std::thread::sleep(Duration::from_millis(100));
    }
    if alive(body) {
        return Err(format!(
            "the body outlived the first KILL's grace by {}s",
            Instant::now().duration_since(deadline).as_secs_f32()
        ));
    }
    Ok(())
}

#[test]
fn a_later_kill_byte_does_not_push_back_the_supervisors_grace() -> Test {
    let dir = Scratch::new("supervisor-grace")?;
    let (control, _control_keep) = UnixStream::pair()?;
    let (gate_read, gate_write) = std::io::pipe()?;
    let mut supervisor = hermetic(KOA, &dir)
        .arg("--worker")
        .stdin(Stdio::from(OwnedFd::from(control)))
        .stdout(Stdio::from(OwnedFd::from(gate_read)))
        .stderr(Stdio::null())
        .spawn()?;
    let mut gate = File::from(OwnedFd::from(gate_write));
    gate.write_all(b"1").unwrap();
    gate.flush().unwrap();
    let outcome = grace_probe(supervisor.id(), &mut gate);
    drop(gate);
    drop(_control_keep);
    let _ = supervisor.wait();
    if let Err(problem) = outcome {
        panic!("{problem}");
    }
    Ok(())
}

#[test]
fn a_supervisor_that_cannot_lead_its_session_exits_with_an_error() -> Test {
    let dir = Scratch::new("supervisor-setsid")?;
    let (control, _control_keep) = UnixStream::pair()?;
    let (gate_read, gate_write) = std::io::pipe()?;
    let mut supervisor = hermetic(KOA, &dir)
        .arg("--worker")
        .process_group(0)
        .stdin(Stdio::from(OwnedFd::from(control)))
        .stdout(Stdio::from(OwnedFd::from(gate_read)))
        .spawn()?;
    let mut gate = File::from(OwnedFd::from(gate_write));
    gate.write_all(b"1").unwrap();
    gate.flush().unwrap();
    let outcome = refused_before_running(&mut supervisor);
    drop(gate);
    drop(_control_keep);
    outcome
}

fn refused_before_running(supervisor: &mut Child) -> Test {
    let end = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = supervisor.try_wait()? {
            break Ok(status);
        }
        if Instant::now() >= end {
            break Err("the supervisor kept running although setsid refused it a session");
        }
        std::thread::sleep(Duration::from_millis(25));
    };
    let status = match status {
        Ok(status) => status,
        Err(problem) => {
            for pid in children_of(supervisor.id()).unwrap_or_default() {
                kill(pid);
            }
            let _ = supervisor.kill();
            let _ = supervisor.wait();
            return Err(problem.into());
        }
    };
    if status.success() {
        return Err(format!("the supervisor exited successfully: {status}").into());
    }
    Ok(())
}
