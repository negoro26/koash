//! What passes between the stages of a pipeline: text, or a table as Arrow batches.
//!
//! A builtin produces a table only if the next reader wants one. Each builtin declares how it
//! reads and writes (`Signature` and the hooks of `Builtin`); this module is the only place
//! that combines those declarations into an answer for a whole pipeline.

use std::path::PathBuf;

use shell_syntax::ast::{RedirectKind, Redirection, Word, WordPart};

use super::builtin::{Builtin, ReadBound};
use super::pipeline::{Kind, Stage};
use super::sink::{Sink, Terminal};
use crate::{Fds, Session, find_executable};

/// The stages after one that is about to write, and where the last of them writes to.
pub(super) struct Downstream<'a> {
    pub rest: &'a [Stage<'a>],
    pub ambient: &'a Fds,
    pub terminal: Terminal,
}

impl Downstream<'_> {
    /// Whether `builtin` should write text for the stages after it.
    pub(super) fn wants_text(
        &self,
        session: &Session,
        builtin: &dyn Builtin,
        stage: &Stage,
    ) -> bool {
        self.first_reader_takes_text(session, !builtin.signature().prints_hashlines())
            || builtin.streams_stdin(&stage.argv[1..], true)
                && (self.reads_few_bytes()
                    || stage.fused.is_none() && stage.argv.len() == 2 && self.only_prints_lines())
    }

    fn end_wants_text(&self) -> bool {
        Sink::from_fds(self.ambient, self.terminal).wants_text()
    }

    /// Looks through stages that only relay their input to the first one that uses it.
    fn first_reader_takes_text(&self, session: &Session, mut table: bool) -> bool {
        for (at, stage) in self.rest.iter().enumerate() {
            if !relays(stage) {
                return takes_text(session, stage, table);
            }
            if redirects_stdout(stage.redirs) {
                return true;
            }
            if at + 1 == self.rest.len() {
                return self.end_wants_text();
            }
            // a relay turns a table that reaches it into text
            table = false;
        }
        false
    }

    /// `head -c N` needs no more than N bytes, so the producer can stream and stop early.
    fn reads_few_bytes(&self) -> bool {
        self.rest
            .iter()
            .find(|stage| !relays(stage) || stage.has_redirs())
            .and_then(|stage| stage.builtin()?.read_bound(&stage.argv[1..]))
            .is_some_and(|bound| matches!(bound, ReadBound::Bytes(_)))
    }

    /// A search and its line limit that run as one, with nobody after them asking for a table.
    fn only_prints_lines(&self) -> bool {
        let [search, window, after @ ..] = self.rest else {
            return false;
        };
        search.fused.as_ref().is_some_and(|f| f.uses_only_text())
            && match after {
                [] => redirects_stdout(window.redirs) || self.end_wants_text(),
                [next, ..] => matches!(next.kind, Kind::External(_) | Kind::Detached(_)),
            }
    }
}

/// A stage that hands its standard input on unchanged, such as `cat` without arguments.
pub(super) fn relays(stage: &Stage) -> bool {
    stage
        .builtin()
        .is_some_and(|b| b.relays_stdin(&stage.argv[1..]))
        && stage.fused.is_none()
        && stage.has_no_env_or_assigns()
        && !redirects_stdin(stage.redirs)
}

fn takes_text(session: &Session, stage: &Stage, table: bool) -> bool {
    match &stage.kind {
        Kind::External(_) | Kind::Detached(_) => true,
        Kind::Builtin(builtin) => {
            let table = table && !redirects_stdin(stage.redirs);
            text_twin(session, *builtin, stage, table).is_some()
        }
        _ => false,
    }
}

pub(super) fn text_twin(
    session: &Session,
    builtin: &dyn Builtin,
    stage: &Stage,
    reads_table: bool,
) -> Option<Vec<PathBuf>> {
    let writes = builtin.text_writes(&stage.argv[1..])?;
    if reads_table || find_executable(session, &stage.argv[0]).is_none() {
        return None;
    }
    Some(writes.iter().map(|raw| session.resolve_path(raw)).collect())
}

pub(super) fn use_system_text(session: &Session, stages: &mut [Stage], terminal: Terminal) {
    let reads_table = |stage: &Stage| {
        stage
            .builtin()
            .is_some_and(|builtin| !builtin.signature().text_tool)
    };
    for at in 0..stages.len() {
        let (stage, rest) = (&stages[at], &stages[at + 1..]);
        let Some(builtin) = stage.builtin() else {
            continue;
        };
        if stage.argv[0] != builtin.signature().name || !builtin.system_text(&stage.argv[1..]) {
            continue;
        }
        let as_text = redirects_stdout(stage.redirs)
            || if rest.is_empty() {
                Sink::from_fds(&session.fds, terminal).wants_text()
            } else {
                !rest.iter().any(reads_table)
            };
        if as_text && find_executable(session, &stage.argv[0]).is_some() {
            stages[at].kind = Kind::External(None);
        }
    }
}

fn redirects_stdout(redirs: &[Redirection]) -> bool {
    redirs.iter().any(|r| {
        r.touches(1)
            && matches!(
                r.kind,
                RedirectKind::Write
                    | RedirectKind::Append
                    | RedirectKind::Clobber
                    | RedirectKind::ReadWrite
                    | RedirectKind::DupWrite
            )
    })
}

pub(super) fn redirects_stdin(redirs: &[Redirection]) -> bool {
    redirs.iter().any(|r| {
        r.touches(0)
            && !matches!(
                r.kind,
                RedirectKind::Write
                    | RedirectKind::Append
                    | RedirectKind::Clobber
                    | RedirectKind::DupWrite
            )
    })
}

pub(super) fn may_overwrite_files(rest: &[Stage]) -> bool {
    rest.iter().any(|stage| {
        let names_output = match stage.kind {
            Kind::Builtin(builtin) => builtin
                .text_writes(&stage.argv[1..])
                .is_some_and(|files| !files.is_empty()),
            Kind::External(_) => false,
            _ => true,
        };
        names_output
            || stage.redirs.iter().any(|r| {
                matches!(
                    r.kind,
                    RedirectKind::Write
                        | RedirectKind::Append
                        | RedirectKind::Clobber
                        | RedirectKind::ReadWrite
                        | RedirectKind::WriteBoth
                        | RedirectKind::AppendBoth
                ) && !is_dev_null(&r.target)
            })
    })
}

fn is_dev_null(word: &Word) -> bool {
    matches!(word.parts.as_slice(), [WordPart::Literal { text, .. }] if text == "/dev/null")
}
