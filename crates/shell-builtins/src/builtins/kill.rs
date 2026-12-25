use nix::sys::signal::{Signal, kill as nix_kill, killpg};
use nix::unistd::Pid;
use shell_core::value::{Code, Status, StructuredDiagnostic, Value};
use shell_core::{JobState, Session};

use super::common::usage_error;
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

enum Target {
    Process(Pid),
    Job(usize),
}

fn run_kill(session: &mut Session, args: &[String]) -> Run {
    let (sig, operands) = match args {
        [flag, rest @ ..] if matches!(flag.as_str(), "-l" | "-L") => return Ok(list(rest)),
        [flag, name, rest @ ..] if matches!(flag.as_str(), "-s" | "-n") => {
            (parse_signal(name)?, rest)
        }
        [flag, rest @ ..] if flag.len() > 1 && flag.starts_with('-') && !flag.starts_with("--") => {
            (parse_signal(&flag[1..])?, rest)
        }
        [dashes, rest @ ..] if dashes == "--" => (Some(Signal::SIGTERM), rest),
        _ => (Some(Signal::SIGTERM), args),
    };
    let targets = operands
        .iter()
        .map(|operand| parse_target(operand))
        .collect::<Result<Vec<_>, _>>()?;
    if targets.is_empty() {
        return Err(usage_error("kill requires at least one PID or %JOB", USAGE));
    }

    let mut delivered = false;
    for (operand, target) in operands.iter().zip(targets) {
        if sig.is_none() {
            shell_core::reap_background_jobs_silent(session);
        }
        match deliver(session, target, sig) {
            Ok(()) => delivered = true,
            Err(what) => {
                fail(session, Code::Kill, format!("kill: ({operand}): {what}"));
            }
        }
    }
    if delivered {
        session.settle_status(Status::OK);
    }
    Ok(Value::Empty)
}

fn list(operands: &[String]) -> Value {
    let name = |sig: Signal| sig.as_str().trim_start_matches("SIG").to_string();
    let mut out = String::new();
    if operands.is_empty() {
        for sig in Signal::iterator() {
            out.push_str(&format!("{}) SIG{}\n", sig as i32, name(sig)));
        }
    }
    for operand in operands {
        match parse_signal(operand) {
            Ok(Some(sig)) if operand.parse::<i32>().is_ok() => out.push_str(&name(sig)),
            Ok(Some(sig)) => out.push_str(&(sig as i32).to_string()),
            _ => continue,
        }
        out.push('\n');
    }
    Value::from_bytes(out.into_bytes())
}

fn parse_target(operand: &str) -> Result<Target, StructuredDiagnostic> {
    let invalid = || {
        usage_error(
            format!("kill: invalid process id or job '{operand}'"),
            USAGE,
        )
    };
    match operand.strip_prefix('%') {
        Some(id) => id.parse().map(Target::Job).map_err(|_| invalid()),
        None => operand
            .parse()
            .map(|pid| Target::Process(Pid::from_raw(pid)))
            .map_err(|_| invalid()),
    }
}

fn deliver(session: &Session, target: Target, sig: Option<Signal>) -> Result<(), &'static str> {
    let id = match target {
        Target::Process(pid) => {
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
            return nix_kill(pid, sig).map_err(|e| e.desc());
        }
        Target::Job(id) => id,
    };
    let job = session
        .jobs
        .iter()
        .find(|j| j.id == id && !j.disowned)
        .ok_or("no such job")?;
    let send = |sig: Option<Signal>| {
        if job.pgid != session.shell_pgid {
            return killpg(job.pgid, sig);
        }
        job.pids.iter().try_for_each(|&pid| nix_kill(pid, sig))
    };
    send(sig).map_err(|e| e.desc())?;
    if job.state == JobState::Stopped
        && sig.is_some_and(|sig| !matches!(sig, Signal::SIGCONT | Signal::SIGKILL))
    {
        let _ = send(Some(Signal::SIGCONT));
    }
    Ok(())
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
