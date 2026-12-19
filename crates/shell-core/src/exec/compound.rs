use super::sink::{Sink, Terminal};
use crate::sys::pattern::Pattern;
use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Function, Session};
use shell_syntax::ast::{
    Arith, CaseEnd, Compound, CompoundKind, ListItem, Name, Redirection, Word,
};

use super::cond;
use super::pipeline::{Ctx, Flow, Outcome, Run, expand, failure, killed, report, run_list, stop};
use super::redirect;
use super::traps;

const MAX_CALL_DEPTH: u32 = 2000;

pub(crate) fn run(session: &mut Session, compound: &Compound, ctx: &Ctx<'_>) -> Outcome {
    with_redirections(session, ctx, &compound.redirections, |session| {
        run_kind(session, &compound.kind, ctx)
    })
}

pub(crate) fn with_redirections(
    session: &mut Session,
    ctx: &Ctx<'_>,
    redirs: &[Redirection],
    body: impl FnOnce(&mut Session) -> Outcome,
) -> Outcome {
    if redirs.is_empty() {
        return body(session);
    }
    if redirs.iter().any(redirect::writes_file) {
        session.begin_tx("redirect");
    }
    let mut fds = session.fds.clone();
    if let Err(err) = redirect::apply(session, ctx, &mut fds, redirs) {
        session.finish_tx();
        return failure(session, ctx, &err, true);
    }
    session.finish_tx();
    let saved = std::mem::replace(&mut session.fds, fds);
    let out = body(session);
    session.fds = saved;
    out
}

fn status_of(session: &Session, flow: Flow) -> Outcome {
    Outcome {
        status: session.last_status,
        flow,
    }
}

fn list(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Outcome {
    let flow = run_list(session, items, ctx);
    status_of(session, flow)
}

fn finished(session: &mut Session, status: Status) -> Outcome {
    session.last_status = status;
    Outcome::of(status)
}

fn eval(session: &mut Session, ctx: &Ctx<'_>, expr: &Arith) -> Run<i64> {
    expand(session, ctx, true, |e| e.arith_command(expr))
}

fn run_kind(session: &mut Session, kind: &CompoundKind, ctx: &Ctx<'_>) -> Outcome {
    match kind {
        CompoundKind::Brace(items) => list(session, items, ctx),
        CompoundKind::Subshell(items) => Outcome::of(session.scoped(|s| {
            run_list(s, items, ctx);
            traps::run_exit_trap(s, ctx.terminal, ctx.registry)
        })),
        CompoundKind::If {
            branches,
            otherwise,
        } => {
            for branch in branches {
                let flow = condition(session, &branch.cond, ctx);
                if flow != Flow::Next {
                    return status_of(session, flow);
                }
                if session.last_status.is_ok() {
                    return list(session, &branch.body, ctx);
                }
            }
            match otherwise {
                Some(body) => list(session, body, ctx),
                None => finished(session, Status::OK),
            }
        }
        CompoundKind::Loop { until, cond, body } => iterate(
            session,
            ctx,
            body,
            |s| {
                let flow = condition(s, cond, ctx);
                if flow != Flow::Next {
                    return Err(status_of(s, flow));
                }
                Ok(s.last_status.is_ok() != *until)
            },
            |_| Ok(()),
        ),
        CompoundKind::For { var, words, body } => for_in(session, var, words.as_deref(), body, ctx),
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
        } => {
            if let Some(init) = init
                && let Err(out) = eval(session, ctx, init)
            {
                return out;
            }
            iterate(
                session,
                ctx,
                body,
                |s| match cond {
                    Some(cond) => Ok(eval(s, ctx, cond)? != 0),
                    None => Ok(true),
                },
                |s| {
                    step.as_ref()
                        .map_or(Ok(()), |step| eval(s, ctx, step).map(drop))
                },
            )
        }
        CompoundKind::Case { word, arms } => {
            let subject = match expand(session, ctx, true, |e| e.string(word)) {
                Ok(subject) => subject,
                Err(out) => return out,
            };
            let mut status = Status::OK;
            let mut forced = false;
            for arm in arms {
                if !forced {
                    match arm_matches(session, ctx, &arm.patterns, &subject) {
                        Ok(true) => {}
                        Ok(false) => continue,
                        Err(out) => return out,
                    }
                }
                let flow = run_list(session, &arm.body, ctx);
                status = session.last_status;
                if flow != Flow::Next {
                    return Outcome { status, flow };
                }
                match arm.end {
                    CaseEnd::Break => break,
                    CaseEnd::FallThrough => forced = true,
                    CaseEnd::TestNext => forced = false,
                }
            }
            finished(session, status)
        }
        CompoundKind::Arith(expr) => match eval(session, ctx, expr) {
            Ok(value) => Outcome::of(Status::from_success(value != 0)),
            Err(out) => out,
        },
        CompoundKind::Test(expr) => match cond::eval(session, ctx, expr) {
            Ok(truth) => Outcome::of(Status::from_success(truth)),
            Err(out) => out,
        },
    }
}

fn condition(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Flow {
    session.begin_condition();
    let flow = run_list(session, items, ctx);
    session.end_condition();
    flow
}

fn iterate(
    session: &mut Session,
    ctx: &Ctx<'_>,
    body: &[ListItem],
    mut head: impl FnMut(&mut Session) -> Run<bool>,
    mut tail: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    session.begin_loop();
    let mut status = Status::OK;
    let out = loop {
        if killed(session) {
            break status_of(session, Flow::Exit);
        }
        match head(session) {
            Ok(true) => {}
            Ok(false) => break finished(session, status),
            Err(out) => break out,
        }
        let flow = run_list(session, body, ctx);
        status = session.last_status;
        match flow {
            Flow::Next | Flow::Continue(0 | 1) => {}
            Flow::Break(0 | 1) => break finished(session, status),
            Flow::Break(n) => {
                break Outcome {
                    status,
                    flow: Flow::Break(n - 1),
                };
            }
            Flow::Continue(n) => {
                break Outcome {
                    status,
                    flow: Flow::Continue(n - 1),
                };
            }
            Flow::Return | Flow::Exit | Flow::Abort => break Outcome { status, flow },
        }
        if let Err(out) = tail(session) {
            break out;
        }
    };
    session.end_loop();
    out
}

fn for_in(
    session: &mut Session,
    var: &Name,
    words: Option<&[Word]>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
    let (items, _lease) = match words {
        None => (session.vars.positional().to_vec(), None),
        Some(words) => match expand(session, ctx, true, |e| {
            let items = e.words(words)?;
            Ok((items, Some(e.take_lease())))
        }) {
            Ok(held) => held,
            Err(out) => return out,
        },
    };
    let mut items = items.into_iter();
    iterate(
        session,
        ctx,
        body,
        |s| {
            let Some(item) = items.next() else {
                return Ok(false);
            };
            s.vars.set_scalar(var, item).map_err(|err| {
                let diag = StructuredDiagnostic::new(Code::Assign, err.to_string(), None, None);
                report(s, ctx, &diag);
                finished(s, Status::FAILURE)
            })?;
            Ok(true)
        },
        |_| Ok(()),
    )
}

fn arm_matches(
    session: &mut Session,
    ctx: &Ctx<'_>,
    patterns: &[Word],
    subject: &str,
) -> Run<bool> {
    for word in patterns {
        let text = expand(session, ctx, true, |e| e.pattern(word))?;
        let fold = session.options.nocasematch;
        if Pattern::compile(&[(&text, false)])
            .folded(fold)
            .matches(subject)
        {
            return Ok(true);
        }
    }
    Ok(false)
}

pub(crate) fn call(
    session: &mut Session,
    function: &Function,
    args: &[String],
    terminal: Terminal,
    registry: &'static dyn super::builtin::Registry,
) -> Outcome {
    if session.call_depth() >= MAX_CALL_DEPTH {
        let message = format!(
            "{}: maximum function nesting level exceeded ({MAX_CALL_DEPTH})",
            function.def.name
        );
        Sink::from_fds(&session.fds, terminal).diag(&StructuredDiagnostic::new(
            Code::Nesting,
            message,
            None,
            None,
        ));
        session.last_status = Status::FAILURE;
        return Outcome {
            status: Status::FAILURE,
            flow: stop(session, Status::FAILURE),
        };
    }
    let saved = session.vars.replace_positional(args.to_vec());
    session.vars.push_function(function.def.name.as_str());
    session.begin_call();
    let ctx = Ctx::new(terminal, registry, &function.source);
    let inherited = traps::enter_function(session);
    let out = run(session, &function.def.body, &ctx);
    traps::leave_function(session, inherited, out.flow, terminal, registry);
    session.end_call();
    session.vars.pop_frame();
    session.vars.set_positional(saved);
    match out.flow {
        Flow::Return => Outcome::of(out.status),
        _ => out,
    }
}
