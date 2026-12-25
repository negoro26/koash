use super::sink::{Sink, Terminal};
use crate::sys::pattern::Matcher;
use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Function, Session};
use shell_syntax::ast::{
    Arith, CaseEnd, Compound, CompoundKind, ListItem, Name, Redirection, Word, WordPart,
};

use super::cond;
use super::coproc;
use super::expand::{globs, iter_default_ifs};
use super::fast_loop;
use super::pipeline::{Ctx, Flow, Outcome, Run, expand, failure, killed, report, run_list, stop};
use super::redirect;
use super::select;
use super::spell;
use super::traps;
use super::xtrace;

const MAX_CALL_DEPTH: u32 = 2000;

pub(crate) fn run(session: &mut Session, compound: &Compound, ctx: &Ctx<'_>) -> Outcome {
    session.command = compound.span;
    with_redirections(session, ctx, &compound.redirections, |session| {
        run_kind(session, compound, ctx)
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

pub(super) fn status_of(session: &Session, flow: Flow) -> Outcome {
    Outcome {
        status: session.last_status,
        flow,
    }
}

fn list(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Outcome {
    let flow = run_list(session, items, ctx);
    status_of(session, flow)
}

pub(super) fn finished(session: &mut Session, status: Status) -> Outcome {
    session.last_status = status;
    Outcome::of(status)
}

pub(super) fn eval(session: &mut Session, ctx: &Ctx<'_>, expr: &Arith) -> Run<i64> {
    expand(session, ctx, true, |e| e.arith_command(expr))
}

#[inline]
fn announce(
    session: &mut Session,
    compound: &Compound,
    ctx: &Ctx<'_>,
    text: impl FnOnce() -> String,
) -> Run<()> {
    if session.debug_armed() {
        return announce_now(session, compound, ctx, text());
    }
    Ok(())
}

#[cold]
#[inline(never)]
fn announce_now(
    session: &mut Session,
    compound: &Compound,
    ctx: &Ctx<'_>,
    text: String,
) -> Run<()> {
    session.vars.set_lineno(ctx.line_at(compound.span.start));
    if traps::fire_debug(session, ctx.terminal, ctx.registry, Some(text)) {
        return Err(status_of(session, Flow::Exit));
    }
    Ok(())
}

#[inline]
fn trace(session: &mut Session, compound: &Compound, ctx: &Ctx<'_>, text: impl FnOnce() -> String) {
    if session.options.xtrace {
        session.vars.set_lineno(ctx.line_at(compound.span.start));
        xtrace::line(session, ctx, text().trim_end());
    }
}

#[inline]
fn eval_shown<'a>(
    session: &mut Session,
    compound: &Compound,
    ctx: &Ctx<'_>,
    expr: &Arith,
    written: impl FnOnce() -> &'a str,
) -> Run<i64> {
    if session.options.xtrace {
        return eval_traced(session, compound, ctx, expr, written());
    }
    eval(session, ctx, expr)
}

#[cold]
#[inline(never)]
fn eval_traced(
    session: &mut Session,
    compound: &Compound,
    ctx: &Ctx<'_>,
    expr: &Arith,
    written: &str,
) -> Run<i64> {
    session.vars.set_lineno(ctx.line_at(compound.span.start));
    expand(session, ctx, true, |e| e.arith_traced(expr, written))
}

fn run_kind(session: &mut Session, compound: &Compound, ctx: &Ctx<'_>) -> Outcome {
    let written = || spell::without_redirections(ctx, compound).to_string();
    match &compound.kind {
        CompoundKind::Brace(items) => list(session, items, ctx),
        CompoundKind::Subshell(items) => {
            let status = session.scoped(|s| {
                s.hide_outer_jobs();
                s.fds = s.without_coprocs(&s.fds);
                run_list(s, items, ctx);
                traps::run_exit_trap(s, ctx.terminal, ctx.registry)
            });
            session.note_children(1);
            Outcome::of(status)
        }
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
        CompoundKind::For { var, words, body } => {
            let text = || spell::loop_head(ctx, "for", var, words.as_deref());
            let head = |s: &mut Session| {
                trace(s, compound, ctx, text);
                announce(s, compound, ctx, text)
            };
            for_in(session, var, words.as_deref(), body, ctx, head)
        }
        CompoundKind::Select { var, words, body } => {
            let text = || spell::loop_head(ctx, "select", var, words.as_deref());
            trace(session, compound, ctx, text);
            if let Err(out) = announce(session, compound, ctx, text) {
                return out;
            }
            select::run(session, ctx, var, words.as_deref(), body)
        }
        CompoundKind::Coproc { name, body } => coproc::start(session, ctx, name.as_ref(), body),
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
            ..
        } => arith_for(
            session,
            [init.as_ref(), cond.as_ref(), step.as_ref()],
            body,
            ctx,
            compound,
        ),
        CompoundKind::Case { word, arms } => {
            trace(session, compound, ctx, || spell::case_head(ctx, word));
            if let Err(out) = announce(session, compound, ctx, || spell::case_head(ctx, word)) {
                return out;
            }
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
        CompoundKind::Arith(expr) => {
            match announce(session, compound, ctx, written).and_then(|()| {
                eval_shown(session, compound, ctx, expr, || {
                    spell::arith_body(ctx, compound)
                })
            }) {
                Ok(value) => Outcome::of(Status::from_success(value != 0)),
                Err(out) => out,
            }
        }
        CompoundKind::Test(expr) => {
            match announce(session, compound, ctx, written)
                .and_then(|()| cond::eval(session, ctx, expr))
            {
                Ok(truth) => Outcome::of(Status::from_success(truth)),
                Err(out) => out,
            }
        }
    }
}

fn condition(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Flow {
    session.begin_condition();
    let flow = run_list(session, items, ctx);
    session.end_condition();
    flow
}

pub(super) fn iterate(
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

#[inline(never)]
fn for_in(
    session: &mut Session,
    var: &Name,
    words: Option<&[Word]>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    head: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    if let Some([word]) = words
        && let [WordPart::CommandSubst { body: subst, .. }] = word.parts.as_slice()
    {
        let output = match expand(session, ctx, true, |e| e.command_subst(subst)) {
            Ok(output) => output,
            Err(out) => return out,
        };
        if session.vars.ifs() == " \t\n" && !globs(&output, &session.options) {
            return run_for_default_ifs(session, var, body, ctx, &output, head);
        }
        let (items, _lease) = match expand(session, ctx, true, |e| {
            let mut out = Vec::new();
            e.expand_sole_value(output, &mut out)?;
            Ok((out, Some(e.take_lease())))
        }) {
            Ok(held) => held,
            Err(out) => return out,
        };
        let mut iter = items.iter().map(String::as_str);
        return run_for_strs(session, var, body, ctx, &mut iter, head);
    }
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
    let mut iter = items.iter().map(String::as_str);
    run_for_strs(session, var, body, ctx, &mut iter, head)
}

fn run_for_default_ifs(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    output: &str,
    head: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    if let Some(outcome) = fast_loop::try_for_default_ifs(session, var, body, ctx, output) {
        return outcome;
    }
    let mut items = iter_default_ifs(output);
    iterate_for_strs(session, var, body, ctx, &mut items, Status::OK, head)
}

fn run_for_strs<'a>(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    items: &mut impl Iterator<Item = &'a str>,
    head: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    if let Some(outcome) = fast_loop::try_for_strs(session, var, body, ctx, items) {
        return outcome;
    }
    iterate_for_strs(session, var, body, ctx, items, Status::OK, head)
}

pub(super) fn assign_loop_var(s: &mut Session, var: &Name, item: &str, ctx: &Ctx<'_>) -> Run<()> {
    let assigned = if s.vars.reference(var.as_str()).is_some() {
        s.vars.refer(var, item)
    } else {
        s.vars.set_scalar_str(var, item)
    };
    assigned.map_err(|err| {
        let diag = StructuredDiagnostic::new(Code::Assign, err.to_string(), None, None);
        report(s, ctx, &diag);
        finished(s, Status::FAILURE)
    })
}

pub(super) fn iterate_for_strs<'a>(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    items: &mut impl Iterator<Item = &'a str>,
    initial: Status,
    mut head: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    iterate_from(
        session,
        ctx,
        body,
        initial,
        |s| {
            let Some(item) = items.next() else {
                return Ok(false);
            };
            head(s)?;
            assign_loop_var(s, var, item, ctx)?;
            Ok(true)
        },
        |_| Ok(()),
    )
}

pub(super) fn iterate_from(
    session: &mut Session,
    ctx: &Ctx<'_>,
    body: &[ListItem],
    mut status: Status,
    mut head: impl FnMut(&mut Session) -> Run<bool>,
    mut tail: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    session.begin_loop();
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

pub(super) fn resume_after_body_fail(
    session: &mut Session,
    body: &[ListItem],
    start_idx: usize,
    ctx: &Ctx<'_>,
    head: impl FnMut(&mut Session) -> Run<bool>,
    mut tail: impl FnMut(&mut Session) -> Run<()>,
) -> Outcome {
    session.begin_loop();
    let flow = run_list(session, &body[start_idx..], ctx);
    let status = session.last_status;
    let early = match flow {
        Flow::Next | Flow::Continue(0 | 1) => None,
        Flow::Break(0 | 1) => Some(finished(session, status)),
        Flow::Break(n) => Some(Outcome {
            status,
            flow: Flow::Break(n - 1),
        }),
        Flow::Continue(n) => Some(Outcome {
            status,
            flow: Flow::Continue(n - 1),
        }),
        Flow::Return | Flow::Exit | Flow::Abort => Some(Outcome { status, flow }),
    };
    if let Some(out) = early {
        session.end_loop();
        return out;
    }
    if let Err(out) = tail(session) {
        session.end_loop();
        return out;
    }
    session.end_loop();
    iterate_from(session, ctx, body, status, head, tail)
}

#[cold]
#[inline(never)]
fn watched_part(
    session: &mut Session,
    compound: &Compound,
    ctx: &Ctx<'_>,
    at: usize,
    expr: Option<&Arith>,
) -> Run<i64> {
    let written = spell::header_part(ctx, compound, at);
    announce(session, compound, ctx, || format!("(({written}))"))?;
    match expr {
        Some(expr) => eval_shown(session, compound, ctx, expr, || written),
        None => {
            trace(session, compound, ctx, || "(( 1 ))".to_string());
            Ok(1)
        }
    }
}

#[inline(never)]
fn arith_for(
    session: &mut Session,
    [init, cond, step]: [Option<&Arith>; 3],
    body: &[ListItem],
    ctx: &Ctx<'_>,
    compound: &Compound,
) -> Outcome {
    if let Some(outcome) = fast_loop::try_arith_for(session, init, cond, step, body, ctx) {
        return outcome;
    }
    let run = |s: &mut Session, at: usize, expr: Option<&Arith>| {
        if s.options.xtrace || s.debug_armed() {
            return watched_part(s, compound, ctx, at, expr);
        }
        expr.map_or(Ok(1), |expr| eval(s, ctx, expr))
    };
    if let Err(out) = run(session, 0, init) {
        return out;
    }
    iterate(
        session,
        ctx,
        body,
        |s| Ok(run(s, 1, cond)? != 0),
        |s| run(s, 2, step).map(drop),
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
        let (extglob, fold) = (session.options.extglob, session.options.nocasematch);
        if Matcher::compile(&[(&text, false)], extglob, fold).matches(subject) {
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
    let name = function.def.name.as_str();
    session.vars.push_function(name, function.file.clone());
    session.begin_call();
    let ctx = Ctx::new(terminal, registry, &function.source);
    let withheld = traps::enter_function(session);
    let stopped = session.debug_armed() && {
        let line = ctx.line_at(function.def.span.start);
        session.vars.set_lineno(line);
        traps::fire_debug(session, terminal, registry, None)
    };
    let out = if stopped {
        status_of(session, Flow::Exit)
    } else {
        run(session, &function.def.body, &ctx)
    };
    traps::leave_function(session, withheld, out.flow, terminal, registry);
    session.end_call();
    session.vars.pop_frame();
    session.vars.set_positional(saved);
    match out.flow {
        Flow::Return => Outcome::of(out.status),
        _ => out,
    }
}
