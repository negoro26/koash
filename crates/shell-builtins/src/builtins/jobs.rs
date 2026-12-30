use std::borrow::Cow;

use shell_core::value::{Code, Status, Value};
use shell_core::{FinishedJob, Job, JobState, Session, reap_background_jobs_silent};

use super::disown::{find, latest_first};
use super::fs_ops::fail;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Placement, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "jobs",
    description: "List background and stopped jobs",
    flags: &[
        Flag::short_switch('l', "with process ids"),
        Flag::short_switch('p', "process ids only"),
        Flag::short_switch('n', "only jobs that changed since they were last shown"),
        Flag::short_switch('r', "running jobs only"),
        Flag::short_switch('s', "stopped jobs only"),
    ],
    placement: Placement::Unlisted,
    options_first: true,
    ..Signature::BASE
};

simple!(Jobs, &SIGNATURE, list_jobs);

enum Entry<'a> {
    Live(&'a Job),
    Finished(&'a FinishedJob),
}

impl Entry<'_> {
    fn id(&self) -> usize {
        match self {
            Self::Live(job) => job.id,
            Self::Finished(job) => job.id,
        }
    }

    fn noticed(&self) -> bool {
        match self {
            Self::Live(job) => job.noticed,
            Self::Finished(job) => job.noticed,
        }
    }

    fn is(&self, state: JobState) -> bool {
        matches!(self, Self::Live(job) if job.state == state)
    }

    fn line(&self, session: &Session, mark: char, long: bool) -> String {
        let (pid, state, command, end) = match self {
            Self::Live(job) => {
                let pid = job.leader(session.shell_pgid);
                match job.state {
                    JobState::Running => (pid, Cow::Borrowed("Running"), &job.command, " &"),
                    JobState::Stopped => (pid, Cow::Borrowed("Stopped"), &job.command, ""),
                }
            }
            Self::Finished(job) => {
                let state = match job.status {
                    Status::OK => Cow::Borrowed("Done"),
                    status => Cow::Owned(format!("Exit {status}")),
                };
                (job.pid, state, &job.command, "")
            }
        };
        let id = self.id();
        if long {
            format!("[{id}]{mark} {pid:>5} {state:<27}{command}{end}\n")
        } else {
            format!("[{id}]{mark}  {state:<27}{command}{end}\n")
        }
    }
}

fn list_jobs(session: &mut Session, args: &[String]) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    reap_background_jobs_silent(session);
    let listing = select(session, &args);
    let shell = session.shell();
    let shown = |of: u32, id: usize| of == shell && listing.shown.contains(&id);
    for job in session.jobs.live_mut() {
        job.noticed |= shown(job.shell, job.id);
    }
    for job in session.jobs.finished_mut() {
        job.noticed |= shown(job.shell, job.id);
    }
    for message in listing.missing {
        fail(session, Code::Jobs, format!("jobs: {message}"));
    }
    Ok(Value::from_bytes(listing.text.into_bytes()))
}

#[derive(Default)]
struct Listing {
    text: String,
    shown: Vec<usize>,
    missing: Vec<String>,
}

fn select(session: &Session, args: &Args) -> Listing {
    let shell = session.shell();
    let live = session.visible_jobs();
    let finished: Vec<&FinishedJob> = session
        .jobs
        .finished()
        .iter()
        .filter(|job| job.shell == shell && !job.waited && !job.noticed)
        .collect();
    let mut latest = latest_first(&live).chain(finished.iter().rev().map(|job| job.id));
    let (current, previous) = (latest.next(), latest.next());

    let form = args.last_of(&["l", "p", "n"]);
    let mut listing = Listing::default();
    let mut entries = Vec::new();
    if args.operands.is_empty() {
        entries.extend(live.iter().map(|job| Entry::Live(job)));
        if form != Some("p") {
            entries.extend(finished.iter().map(|job| Entry::Finished(job)));
        }
        match args.last_of(&["r", "s"]) {
            Some("r") => entries.retain(|entry| entry.is(JobState::Running)),
            Some(_) => entries.retain(|entry| entry.is(JobState::Stopped)),
            None => {}
        }
        entries.sort_by_key(Entry::id);
    }
    for operand in &args.operands {
        let spec = match operand.strip_prefix('%') {
            Some(_) => Cow::Borrowed(*operand),
            None => Cow::Owned(format!("%{operand}")),
        };
        let done = finished.iter().find(|job| spec[1..] == job.id.to_string());
        match (find(&live, &spec), done) {
            (Ok(id), _) => entries.extend(
                live.iter()
                    .filter(|job| job.id == id)
                    .map(|job| Entry::Live(job)),
            ),
            (Err(_), Some(job)) => entries.push(Entry::Finished(job)),
            (Err(message), None) => listing.missing.push(message),
        }
    }
    if form == Some("n") {
        entries.retain(|entry| !entry.noticed());
    }

    for entry in &entries {
        if form == Some("p") {
            let pid = match entry {
                Entry::Live(job) => job.leader(session.shell_pgid),
                Entry::Finished(job) => job.pid,
            };
            listing.text.push_str(&format!("{pid}\n"));
            continue;
        }
        let mark = match Some(entry.id()) {
            id if id == current => '+',
            id if id == previous => '-',
            _ => ' ',
        };
        listing
            .text
            .push_str(&entry.line(session, mark, form == Some("l")));
        listing.shown.push(entry.id());
    }
    listing
}
