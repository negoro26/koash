use std::sync::Arc;

use crate::state::session::Coproc;
use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Endpoint, Session, VarError, VarValue};
use shell_syntax::ast::{Name, Pipeline, Word};

use super::pipeline::{Ctx, Outcome, expand, report, run_pipeline};
use super::sink::Sink;
use super::wiring::pipe;

const DEFAULT_NAME: &str = "COPROC";
const HIGHEST_FD: u32 = 62;

fn refuse(session: &Session, ctx: &Ctx<'_>, message: String) {
    let diag = StructuredDiagnostic::new(Code::Assign, message, None, None);
    report(session, ctx, &diag);
}

#[inline(never)]
pub(super) fn start(
    session: &mut Session,
    ctx: &Ctx<'_>,
    name: Option<&Word>,
    body: &Pipeline,
) -> Outcome {
    let text = match name {
        Some(word) => match expand(session, ctx, true, |e| e.string(word)) {
            Ok(text) => text,
            Err(out) => return out,
        },
        None => DEFAULT_NAME.to_string(),
    };
    let (Some(array), Some(pid_name)) = (Name::parse(&text), Name::parse(&format!("{text}_PID")))
    else {
        refuse(session, ctx, format!("`{text}': not a valid identifier"));
        return Outcome::of(Status::FAILURE);
    };
    let pipes = pipe().and_then(|input| Ok((input, pipe()?)));
    let ((child_in, to_child), (from_child, child_out)) = match pipes {
        Ok(pipes) => pipes,
        Err(err) => {
            Sink::from_fds(&session.fds, ctx.terminal).diag(&err.diag);
            return Outcome::of(err.status);
        }
    };
    let before = session.jobs.next_id();
    let outer = session.fds.clone();
    session.fds.set(0, Endpoint::File(Arc::new(child_in)));
    session.fds.set(1, Endpoint::File(Arc::new(child_out)));
    let end = run_pipeline(session, body, true, ctx, false);
    session.fds = outer;
    let Some(pid) = session.vars.last_background() else {
        return end;
    };
    if session.jobs.next_id() == before {
        return end;
    }
    let mut free = (3..=HIGHEST_FD)
        .rev()
        .filter(|fd| session.fds.get(*fd).is_none());
    let (Some(read), Some(write)) = (free.next(), free.next()) else {
        refuse(session, ctx, format!("{text}: no free descriptor"));
        return Outcome::of(Status::FAILURE);
    };
    let ends = [(read, from_child), (write, to_child)].map(|(number, fd)| {
        let fd = Arc::new(fd);
        let end = Arc::downgrade(&fd);
        session.fds.set(number, Endpoint::File(fd));
        (number, end)
    });
    let numbers = [(0, read.to_string()), (1, write.to_string())].into();
    let assigned: Result<(), VarError> = session
        .vars
        .assign(&array, VarValue::Indexed(numbers))
        .and_then(|()| session.vars.set_scalar(&pid_name, pid.to_string()));
    if let Err(err) = assigned {
        refuse(session, ctx, err.to_string());
    }
    session.coprocs.push(Coproc {
        job: before,
        shell: session.shell(),
        names: [array, pid_name],
        ends,
    });
    end
}
