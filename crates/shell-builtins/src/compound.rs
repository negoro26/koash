use shell_kernel::pattern::Pattern;
use shell_kernel::{FrameKind, Function, Session};
use shell_surface::SurfaceMode;
use shell_syntax::ast::{
    Arith, CaseArm, CaseEnd, Compound, CompoundKind, CondBranch, ListItem, Name, Word,
};
use shell_value::StructuredDiagnostic;

use crate::cond;
use crate::expand::Expander;
use crate::pipeline::{
    Ctx, Flow, Outcome, failure, killed, redirect_failure, report, run_list, stop,
};
use crate::redirect;
use crate::sink::Sink;
use crate::traps;

const MAX_CALL_DEPTH: u32 = 2000;

pub(crate) fn run(session: &mut Session, compound: &Compound, ctx: &Ctx<'_>) -> Outcome {
    with_redirections(session, ctx, &compound.redirections, |session| {
        run_kind(session, &compound.kind, ctx)
    })
}

pub(crate) fn with_redirections(
    session: &mut Session,
    ctx: &Ctx<'_>,
    redirs: &[shell_syntax::ast::Redirection],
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
        return redirect_failure(session, ctx, err, true);
    }
    session.finish_tx();
    let saved = std::mem::replace(&mut session.fds, fds);
    let out = body(session);
    session.fds = saved;
    out
}

fn run_kind(session: &mut Session, kind: &CompoundKind, ctx: &Ctx<'_>) -> Outcome {
    match kind {
        CompoundKind::Brace(items) => list(session, items, ctx),
        CompoundKind::Subshell(items) => subshell(session, items, ctx),
        CompoundKind::If {
            branches,
            otherwise,
        } => conditional(session, branches, otherwise.as_deref(), ctx),
        CompoundKind::Loop { until, cond, body } => {
            session.begin_loop();
            let out = repeat(session, *until, cond, body, ctx);
            session.end_loop();
            out
        }
        CompoundKind::For { var, words, body } => {
            session.begin_loop();
            let out = for_in(session, var, words.as_deref(), body, ctx);
            session.end_loop();
            out
        }
        CompoundKind::ArithFor {
            init,
            cond,
            step,
            body,
        } => {
            session.begin_loop();
            let out = for_arith(
                session,
                init.as_ref(),
                cond.as_ref(),
                step.as_ref(),
                body,
                ctx,
            );
            session.end_loop();
            out
        }
        CompoundKind::Case { word, arms } => case(session, word, arms, ctx),
        CompoundKind::Arith(expr) => match eval(session, ctx, expr) {
            Ok(value) => Outcome::of(i32::from(value == 0)),
            Err(out) => out,
        },
        CompoundKind::Test(expr) => match cond::eval(session, ctx, expr) {
            Ok(true) => Outcome::of(0),
            Ok(false) => Outcome::of(1),
            Err(out) => out,
        },
    }
}

fn list(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Outcome {
    let flow = run_list(session, items, ctx);
    Outcome {
        status: session.last_status,
        flow,
    }
}

fn subshell(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Outcome {
    let status = session.scoped(|s| {
        run_list(s, items, ctx);
        traps::run_exit_trap(s, ctx.mode)
    });
    Outcome::of(status)
}

fn condition(session: &mut Session, items: &[ListItem], ctx: &Ctx<'_>) -> Flow {
    session.begin_condition();
    let flow = run_list(session, items, ctx);
    session.end_condition();
    flow
}

fn conditional(
    session: &mut Session,
    branches: &[CondBranch],
    otherwise: Option<&[ListItem]>,
    ctx: &Ctx<'_>,
) -> Outcome {
    for branch in branches {
        let flow = condition(session, &branch.cond, ctx);
        if flow != Flow::Next {
            return Outcome {
                status: session.last_status,
                flow,
            };
        }
        if session.last_status == 0 {
            return list(session, &branch.body, ctx);
        }
    }
    match otherwise {
        Some(body) => list(session, body, ctx),
        None => {
            session.last_status = 0;
            Outcome::of(0)
        }
    }
}

enum Step {
    Again,
    Stop,
    Unwind(Flow),
}

fn step(flow: Flow) -> Step {
    match flow {
        Flow::Next | Flow::Continue(0 | 1) => Step::Again,
        Flow::Break(0 | 1) => Step::Stop,
        Flow::Break(n) => Step::Unwind(Flow::Break(n - 1)),
        Flow::Continue(n) => Step::Unwind(Flow::Continue(n - 1)),
        Flow::Return | Flow::Exit => Step::Unwind(flow),
    }
}

fn finished(session: &mut Session, status: i32) -> Outcome {
    session.last_status = status;
    Outcome::of(status)
}

fn interrupted(session: &mut Session) -> Outcome {
    Outcome {
        status: session.last_status,
        flow: Flow::Exit,
    }
}

fn repeat(
    session: &mut Session,
    until: bool,
    cond: &[ListItem],
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
    let mut status = 0;
    loop {
        if killed(session) {
            return interrupted(session);
        }
        let flow = condition(session, cond, ctx);
        if flow != Flow::Next {
            return Outcome {
                status: session.last_status,
                flow,
            };
        }
        if (session.last_status == 0) == until {
            return finished(session, status);
        }
        let flow = run_list(session, body, ctx);
        status = session.last_status;
        match step(flow) {
            Step::Again => {}
            Step::Stop => return finished(session, status),
            Step::Unwind(flow) => return Outcome { status, flow },
        }
    }
}

fn for_in(
    session: &mut Session,
    var: &Name,
    words: Option<&[Word]>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
    let items = match words {
        None => session.vars.positional().to_vec(),
        Some(words) => match Expander::new(session, ctx).words(words) {
            Ok(items) => items,
            Err(err) => return failure(session, ctx, &err, true),
        },
    };
    let mut status = 0;
    for item in items {
        if killed(session) {
            return interrupted(session);
        }
        if let Err(err) = session.vars.set_scalar(var, item) {
            let diag = StructuredDiagnostic::new("E_ASSIGN", err.to_string(), None, None);
            report(session, ctx, &diag);
            return finished(session, 1);
        }
        let flow = run_list(session, body, ctx);
        status = session.last_status;
        match step(flow) {
            Step::Again => {}
            Step::Stop => break,
            Step::Unwind(flow) => return Outcome { status, flow },
        }
    }
    finished(session, status)
}

fn eval(session: &mut Session, ctx: &Ctx<'_>, expr: &Arith) -> Result<i64, Outcome> {
    Expander::new(session, ctx)
        .arith(expr)
        .map_err(|err| failure(session, ctx, &err, false))
}

fn for_arith(
    session: &mut Session,
    init: Option<&Arith>,
    cond: Option<&Arith>,
    advance: Option<&Arith>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
    if let Some(init) = init
        && let Err(out) = eval(session, ctx, init)
    {
        return out;
    }
    let mut status = 0;
    loop {
        if killed(session) {
            return interrupted(session);
        }
        if let Some(cond) = cond {
            match eval(session, ctx, cond) {
                Ok(0) => return finished(session, status),
                Ok(_) => {}
                Err(out) => return out,
            }
        }
        let flow = run_list(session, body, ctx);
        status = session.last_status;
        match step(flow) {
            Step::Again => {}
            Step::Stop => return finished(session, status),
            Step::Unwind(flow) => return Outcome { status, flow },
        }
        if let Some(advance) = advance
            && let Err(out) = eval(session, ctx, advance)
        {
            return out;
        }
    }
}

fn arm_matches(
    session: &mut Session,
    ctx: &Ctx<'_>,
    patterns: &[Word],
    subject: &str,
) -> Result<bool, Outcome> {
    for word in patterns {
        let text = Expander::new(session, ctx)
            .pattern(word)
            .map_err(|err| failure(session, ctx, &err, true))?;
        if Pattern::compile(&[(&text, false)]).matches(subject) {
            return Ok(true);
        }
    }
    Ok(false)
}

fn case(session: &mut Session, word: &Word, arms: &[CaseArm], ctx: &Ctx<'_>) -> Outcome {
    let subject = match Expander::new(session, ctx).string(word) {
        Ok(subject) => subject,
        Err(err) => return failure(session, ctx, &err, true),
    };
    let mut status = 0;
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

pub(crate) fn call(
    session: &mut Session,
    function: &Function,
    args: &[String],
    mode: SurfaceMode,
) -> Outcome {
    if session.call_depth() >= MAX_CALL_DEPTH {
        Sink::from_fds(&session.fds, mode).diag(&StructuredDiagnostic::new(
            "E_NESTING",
            format!(
                "{}: maximum function nesting level exceeded ({MAX_CALL_DEPTH})",
                function.def.name
            ),
            None,
            None,
        ));
        session.last_status = 1;
        return Outcome {
            status: 1,
            flow: stop(session, 1),
        };
    }
    let saved = session.vars.replace_positional(args.to_vec());
    session.vars.push_frame(FrameKind::Function);
    session.begin_call();
    let ctx = Ctx::new(mode, &function.source);
    let out = run(session, &function.def.body, &ctx);
    session.end_call();
    session.vars.pop_frame();
    session.vars.set_positional(saved);
    match out.flow {
        Flow::Return => Outcome::of(out.status),
        _ => out,
    }
}
