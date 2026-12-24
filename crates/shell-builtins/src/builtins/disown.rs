use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Placement, Signature};
use shell_core::exec::sink::Sink;
use shell_core::value::Status;
use shell_core::{Job, JobState, Session};

use crate::alone;

static SIGNATURE: Signature = Signature {
    name: "disown",
    description: "Drop jobs from the job table without stopping them",
    flags: &[
        Flag::short_switch('a', "every job"),
        Flag::short_switch('h', "keep the job in the table"),
        Flag::short_switch('r', "running jobs only"),
    ],
    strict_options: true,
    placement: Placement::SoleStage,
    ..Signature::BASE
};

alone!(Disown, &SIGNATURE, run_disown);

pub(super) fn latest_first(jobs: &[&Job]) -> impl Iterator<Item = usize> {
    let stopped = jobs.iter().rev().filter(|j| j.state == JobState::Stopped);
    let running = jobs.iter().rev().filter(|j| j.state == JobState::Running);
    stopped.chain(running).map(|job| job.id)
}

pub(super) fn find(jobs: &[&Job], spec: &str) -> Result<usize, String> {
    let missing = || format!("{spec}: no such job");
    let Some(name) = spec.strip_prefix('%') else {
        let pid = spec.parse::<i32>().ok();
        return jobs
            .iter()
            .find(|job| job.pids.iter().any(|p| Some(p.as_raw()) == pid))
            .map(|job| job.id)
            .ok_or_else(missing);
    };
    let found = match name {
        "" | "%" | "+" => latest_first(jobs).next(),
        "-" => latest_first(jobs)
            .nth(1)
            .or_else(|| latest_first(jobs).next()),
        _ => match name.parse::<usize>() {
            Ok(id) => jobs.iter().map(|job| job.id).find(|known| *known == id),
            Err(_) => {
                let hit = |job: &&&Job| match name.strip_prefix('?') {
                    Some(text) => job.command.contains(text),
                    None => job.command.starts_with(name),
                };
                let mut hits = jobs.iter().filter(hit).map(|job| job.id);
                let first = hits.next();
                if hits.next().is_some() {
                    return Err(format!("{spec}: ambiguous job spec"));
                }
                first
            }
        },
    };
    found.ok_or_else(missing)
}

fn run_disown(session: &mut Session, args: &[String], sink: &Sink) -> Status {
    let args = match Args::parse(&SIGNATURE, args) {
        Ok(args) => args,
        Err(diag) => {
            sink.diag(&diag);
            return Status::USAGE;
        }
    };
    let shell = session.shell();
    let jobs: Vec<&Job> = session
        .jobs
        .iter()
        .filter(|job| job.shell == shell && !job.disowned)
        .collect();
    let mut status = Status::OK;
    let mut chosen = Vec::new();
    if !args.operands.is_empty() {
        for spec in &args.operands {
            match find(&jobs, spec) {
                Ok(id) => chosen.push(id),
                Err(message) => {
                    sink.stderr_line(&format!("koa: disown: {message}"));
                    status = Status::FAILURE;
                }
            }
        }
    } else if args.has("a") || args.has("r") {
        let wanted = |job: &&&Job| !args.has("r") || job.state == JobState::Running;
        chosen.extend(jobs.iter().filter(wanted).map(|job| job.id));
    } else {
        match find(&jobs, "%+") {
            Ok(id) => chosen.push(id),
            Err(_) => {
                sink.stderr_line("koa: disown: current: no such job");
                status = Status::FAILURE;
            }
        }
    }
    if !args.has("h") {
        for job in &mut session.jobs {
            job.disowned |= chosen.contains(&job.id);
        }
    }
    status
}
