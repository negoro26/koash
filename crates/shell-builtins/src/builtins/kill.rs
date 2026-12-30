use nix::errno::Errno;
use nix::sys::signal::{Signal, kill as nix_kill, killpg};
use nix::unistd::Pid;
use shell_core::value::{Code, Status, StructuredDiagnostic, Value};
use shell_core::{Job, JobState, Session};

use super::common::usage_error;
use super::disown::find;
use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "kill",
    description: "Send a signal to a process or a job (%N)",
    flags: &[
        Flag::valued(
            's',
            "signal",
            "signal name or number; -SIG, -9 and -15 are shorthand",
        ),
        Flag::switch('l', "list", "list signal names"),
    ],
    ..Signature::BASE
};

simple!(Kill, &SIGNATURE, run_kill);

const USAGE: &str = "kill [-s SIGNAL | -SIGNAL] PID|%JOB...";

fn run_kill(session: &mut Session, args: &[String]) -> Run {
    let (sig, operands) = match args {
        [flag, rest @ ..] if matches!(flag.as_str(), "-l" | "-L") => {
            return Ok(list(session, rest));
        }
        [flag, name, rest @ ..] if matches!(flag.as_str(), "-s" | "-n") => {
            (parse_signal(name)?, rest)
        }
        [flag, rest @ ..] if flag.len() > 1 && flag.starts_with('-') && flag != "--" => {
            (parse_signal(&flag[1..])?, rest)
        }
        _ => (Some(Signal::SIGTERM), args),
    };
    let operands = match operands {
        [dashes, rest @ ..] if dashes == "--" => rest,
        _ => operands,
    };
    if operands.is_empty() {
        return Err(usage_error("kill requires at least one PID or %JOB", USAGE));
    }

    let mut delivered = false;
    for operand in operands {
        if sig.is_none() {
            shell_core::reap_background_jobs_silent(session);
        }
        match deliver(session, operand, sig) {
            Ok(()) => delivered = true,
            Err(why) => {
                fail(session, Code::Kill, format!("kill: {why}"));
            }
        }
    }
    if delivered {
        session.settle_status(Status::OK);
    }
    Ok(Value::Empty)
}

fn list(session: &mut Session, operands: &[String]) -> Value {
    let name = |sig: Signal| sig.as_str().trim_start_matches("SIG").to_string();
    let mut out = String::new();
    if operands.is_empty() {
        for sig in Signal::iterator() {
            out.push_str(&format!("{}) SIG{}\n", sig as i32, name(sig)));
        }
    }
    for operand in operands {
        let number = operand.parse::<i32>().ok();
        let signal = match number.filter(|&n| n > 128) {
            Some(status) => parse_signal(&(status - 128).to_string()),
            None => parse_signal(operand),
        };
        match signal {
            Ok(Some(sig)) if number.is_some() => out.push_str(&name(sig)),
            Ok(Some(sig)) => out.push_str(&(sig as i32).to_string()),
            Ok(None) => out.push_str("EXIT"),
            Err(diag) => {
                session.report(diag);
                continue;
            }
        }
        out.push('\n');
    }
    Value::from_bytes(out.into_bytes())
}

fn deliver(session: &Session, operand: &str, sig: Option<Signal>) -> Result<(), String> {
    let refused = |e: Errno| format!("({operand}): {}", e.desc());
    if !operand.starts_with('%') {
        let pid = operand
            .parse()
            .map(Pid::from_raw)
            .map_err(|_| format!("`{operand}': not a pid or valid job spec"))?;
        if let Some(sig) = sig
            && pid == nix::unistd::getpid()
            && sig != Signal::SIGCHLD
            && (shell_core::queues_signal(sig)
                || session
                    .traps
                    .contains_key(sig.as_str().trim_start_matches("SIG")))
        {
            shell_core::queue_signal(sig as i32);
            return Ok(());
        }
        return nix_kill(pid, sig).map_err(refused);
    }
    let jobs: Vec<&Job> = session.jobs.live().iter().filter(|j| !j.disowned).collect();
    let id = match find(&jobs, operand) {
        Err(_) if ended_unnoticed(session, operand) => return Ok(()),
        found => found?,
    };
    let job = jobs
        .iter()
        .find(|job| job.id == id)
        .ok_or_else(|| format!("{operand}: no such job"))?;
    let send = |sig: Option<Signal>| {
        if job.pgid != session.shell_pgid {
            return killpg(job.pgid, sig);
        }
        job.pids.iter().try_for_each(|&pid| nix_kill(pid, sig))
    };
    send(sig).map_err(refused)?;
    if job.state == JobState::Stopped
        && sig.is_some_and(|sig| !matches!(sig, Signal::SIGCONT | Signal::SIGKILL))
    {
        let _ = send(Some(Signal::SIGCONT));
    }
    Ok(())
}

fn ended_unnoticed(session: &Session, operand: &str) -> bool {
    let name = operand.trim_start_matches('%');
    let mut ended = session
        .jobs
        .finished()
        .iter()
        .filter(|job| job.shell == session.shell() && !job.waited && !job.disowned);
    match name {
        "" | "+" | "-" => ended.next().is_some(),
        _ => match name.parse::<usize>() {
            Ok(id) => ended.any(|job| job.id == id),
            Err(_) => ended.any(|job| job.command.starts_with(name)),
        },
    }
}

fn parse_signal(name: &str) -> Result<Option<Signal>, StructuredDiagnostic> {
    let unknown =
        || StructuredDiagnostic::new(Code::Signal, format!("unknown signal `{name}`"), None, None);
    if let Ok(number) = name.parse::<i32>() {
        return match number {
            0 => Ok(None),
            _ => Signal::try_from(number).map(Some).map_err(|_| unknown()),
        };
    }
    let upper = name.to_uppercase();
    format!("SIG{}", upper.trim_start_matches("SIG"))
        .parse()
        .map(Some)
        .map_err(|_| unknown())
}
