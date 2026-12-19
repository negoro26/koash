use super::sink::{Sink, Terminal};
use crate::state::io::decimal;
use crate::state::vars::{CaseAttr, VarValue, Vars};
use crate::sys::pattern::Pattern;
use crate::value::{Code, Status, StructuredDiagnostic};
use crate::{Function, Session};
use shell_syntax::ast::{
    Arith, AssignValue, BinaryOp, CaseEnd, Command, Compound, CompoundKind, ListItem, ListOp, Name,
    Redirection, UnaryOp, Word, WordPart,
};

use super::cond;
use super::expand::iter_default_ifs;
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
        } => arith_for(
            session,
            init.as_ref(),
            cond.as_ref(),
            step.as_ref(),
            body,
            ctx,
        ),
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
    if let Some([word]) = words
        && let [WordPart::CommandSubst { body: subst, .. }] = word.parts.as_slice()
    {
        let output = match expand(session, ctx, true, |e| e.command_subst(subst)) {
            Ok(output) => output,
            Err(out) => return out,
        };
        if session.vars.ifs() == " \t\n"
            && (session.options.noglob
                || memchr::memchr3(b'*', b'?', b'[', output.as_bytes()).is_none())
        {
            return run_for_default_ifs(session, var, body, ctx, &output);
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
        return run_for_strs(session, var, body, ctx, &mut iter);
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
    run_for_strs(session, var, body, ctx, &mut iter)
}

fn run_for_default_ifs(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    output: &str,
) -> Outcome {
    if let Some((mut fast, loop_slot)) = FastLoop::compile_for(session, var, body, ctx.source) {
        if let Some(acc_loop) = AccLoop::from_for(&fast, loop_slot) {
            return acc_loop.run_for_bytes(session, body, ctx, output, &mut fast, loop_slot);
        }
        let mut items = iter_default_ifs(output);
        return run_for_compiled(session, var, body, ctx, &mut fast, loop_slot, &mut items);
    }
    let mut items = iter_default_ifs(output);
    iterate_for_strs(session, var, body, ctx, &mut items, Status::OK)
}

impl AccLoop {
    fn status(self, acc: i64) -> Status {
        if self.is_arith_cmd {
            Status::from_success(acc != 0)
        } else {
            Status::OK
        }
    }

    fn flush(
        self,
        session: &mut Session,
        fast: &mut FastLoop,
        loop_slot: usize,
        acc: i64,
        last_i: i64,
    ) -> Status {
        fast.slots[self.dst] = acc;
        fast.written[self.dst] = true;
        fast.slots[loop_slot] = last_i;
        fast.written[loop_slot] = true;
        let status = self.status(acc);
        fast.flush(session, status);
        status
    }

    fn run_for_bytes(
        self,
        session: &mut Session,
        body: &[ListItem],
        ctx: &Ctx<'_>,
        output: &str,
        fast: &mut FastLoop,
        loop_slot: usize,
    ) -> Outcome {
        let bytes = output.as_bytes();
        let mut pos = 0usize;
        let mut acc = fast.slots[self.dst];
        let mut last_i = 0i64;
        let mut ran_any = false;
        let mut iters: u32 = 0;
        while pos < bytes.len() {
            while pos < bytes.len() && matches!(bytes[pos], b' ' | b'\t' | b'\n') {
                pos += 1;
            }
            if pos >= bytes.len() {
                break;
            }
            iters = iters.wrapping_add(1);
            if iters & 1023 == 0 && killed(session) {
                if ran_any {
                    self.flush(session, fast, loop_slot, acc, last_i);
                }
                return status_of(session, Flow::Exit);
            }
            let start = pos;
            let first = bytes[pos];
            if first.is_ascii_digit() {
                let mut val = i64::from(first - b'0');
                pos += 1;
                let mut ok = true;
                while pos < bytes.len() {
                    let b = bytes[pos];
                    if matches!(b, b' ' | b'\t' | b'\n') {
                        break;
                    }
                    if !b.is_ascii_digit() || first == b'0' || pos - start >= 18 {
                        ok = false;
                        break;
                    }
                    val = val * 10 + i64::from(b - b'0');
                    pos += 1;
                }
                if ok {
                    last_i = val;
                    acc = self.op.apply(acc, val);
                    ran_any = true;
                    continue;
                }
            }
            let status = if ran_any {
                self.flush(session, fast, loop_slot, acc, last_i)
            } else {
                Status::OK
            };
            let mut rest = iter_default_ifs(&output[start..]);
            let var = fast.names[loop_slot].clone();
            return iterate_for_strs(session, &var, body, ctx, &mut rest, status);
        }
        if ran_any {
            let status = self.flush(session, fast, loop_slot, acc, last_i);
            return finished(session, status);
        }
        finished(session, Status::OK)
    }
}

fn run_for_strs<'a>(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    items: &mut impl Iterator<Item = &'a str>,
) -> Outcome {
    if let Some((mut fast, loop_slot)) = FastLoop::compile_for(session, var, body, ctx.source) {
        return run_for_compiled(session, var, body, ctx, &mut fast, loop_slot, items);
    }
    iterate_for_strs(session, var, body, ctx, items, Status::OK)
}

fn run_for_compiled<'a>(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    fast: &mut FastLoop,
    loop_slot: usize,
    items: &mut impl Iterator<Item = &'a str>,
) -> Outcome {
    let mut status = Status::OK;
    let mut ran_any = false;
    let mut iters: u32 = 0;
    while let Some(tok) = items.next() {
        iters = iters.wrapping_add(1);
        if iters & 1023 == 0 && killed(session) {
            if ran_any {
                fast.flush(session, status);
            }
            return status_of(session, Flow::Exit);
        }
        let Some(val) = parse_plain_i64(tok) else {
            if ran_any {
                fast.flush(session, status);
            }
            let mut rest = std::iter::once(tok).chain(items);
            return iterate_for_strs(session, var, body, ctx, &mut rest, status);
        };
        fast.slots[loop_slot] = val;
        fast.written[loop_slot] = true;
        ran_any = true;
        match fast.run_body() {
            Ok(s) => status = s,
            Err(stmt_idx) => {
                fast.flush(session, status);
                return resume_after_body_fail(
                    session,
                    body,
                    stmt_idx,
                    ctx,
                    |s| {
                        let Some(item) = items.next() else {
                            return Ok(false);
                        };
                        assign_loop_var(s, var, item, ctx)?;
                        Ok(true)
                    },
                    |_| Ok(()),
                );
            }
        }
    }
    if ran_any {
        fast.flush(session, status);
    }
    finished(session, status)
}

fn assign_loop_var(s: &mut Session, var: &Name, item: &str, ctx: &Ctx<'_>) -> Run<()> {
    s.vars.set_scalar_str(var, item).map_err(|err| {
        let diag = StructuredDiagnostic::new(Code::Assign, err.to_string(), None, None);
        report(s, ctx, &diag);
        finished(s, Status::FAILURE)
    })
}

fn iterate_for_strs<'a>(
    session: &mut Session,
    var: &Name,
    body: &[ListItem],
    ctx: &Ctx<'_>,
    items: &mut impl Iterator<Item = &'a str>,
    initial: Status,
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
            assign_loop_var(s, var, item, ctx)?;
            Ok(true)
        },
        |_| Ok(()),
    )
}

fn iterate_from(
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

fn resume_after_body_fail(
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

fn arith_for(
    session: &mut Session,
    init: Option<&Arith>,
    cond: Option<&Arith>,
    step: Option<&Arith>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
    if let Some(compiled) = FastLoop::compile_arith_for(session, init, cond, step, body, ctx.source)
    {
        let CompiledArithFor {
            mut fast,
            init: c_init,
            cond: c_cond,
            step: c_step,
        } = compiled;
        if let Some(ref c_init) = c_init
            && fast.eval(c_init).is_err()
        {
            return arith_for_slow(session, init, cond, step, body, ctx);
        }
        if let Some((i_slot, cmp, limit, delta, acc_loop)) =
            match_arith_acc_for(&fast, c_cond.as_ref(), c_step.as_ref())
        {
            let mut i = fast.slots[i_slot];
            let mut acc = fast.slots[acc_loop.dst];
            let mut ran_any = false;
            let mut iters: u32 = 0;
            loop {
                iters = iters.wrapping_add(1);
                if iters & 1023 == 0 && killed(session) {
                    if ran_any {
                        acc_loop.flush(session, &mut fast, i_slot, acc, i);
                    } else {
                        fast.slots[i_slot] = i;
                        fast.flush_vars(session);
                    }
                    return status_of(session, Flow::Exit);
                }
                if !cmp.test(i, limit) {
                    break;
                }
                ran_any = true;
                acc = acc_loop.op.apply(acc, i);
                i = i.wrapping_add(delta);
            }
            if ran_any {
                let status = acc_loop.flush(session, &mut fast, i_slot, acc, i);
                return finished(session, status);
            }
            fast.flush_vars(session);
            return finished(session, Status::OK);
        }
        let mut status = Status::OK;
        let mut ran_any = false;
        let mut iters: u32 = 0;
        loop {
            iters = iters.wrapping_add(1);
            if iters & 1023 == 0 && killed(session) {
                fast.flush_vars(session);
                if ran_any {
                    fast.flush_meta(session, status);
                }
                return status_of(session, Flow::Exit);
            }
            if let Some(ref c_cond) = c_cond {
                match fast.eval(c_cond) {
                    Ok(0) => break,
                    Ok(_) => {}
                    Err(()) => {
                        fast.flush_vars(session);
                        if ran_any {
                            fast.flush_meta(session, status);
                        }
                        return iterate_from(
                            session,
                            ctx,
                            body,
                            status,
                            |s| match cond {
                                Some(cond) => Ok(eval(s, ctx, cond)? != 0),
                                None => Ok(true),
                            },
                            |s| step.map_or(Ok(()), |step| eval(s, ctx, step).map(drop)),
                        );
                    }
                }
            }
            ran_any = true;
            match fast.run_body() {
                Ok(s) => status = s,
                Err(stmt_idx) => {
                    fast.flush(session, status);
                    return resume_after_body_fail(
                        session,
                        body,
                        stmt_idx,
                        ctx,
                        |s| match cond {
                            Some(cond) => Ok(eval(s, ctx, cond)? != 0),
                            None => Ok(true),
                        },
                        |s| step.map_or(Ok(()), |step| eval(s, ctx, step).map(drop)),
                    );
                }
            }
            if let Some(ref c_step) = c_step
                && fast.eval(c_step).is_err()
            {
                fast.flush(session, status);
                if let Some(step) = step
                    && let Err(out) = eval(session, ctx, step)
                {
                    return out;
                }
                return iterate_from(
                    session,
                    ctx,
                    body,
                    status,
                    |s| match cond {
                        Some(cond) => Ok(eval(s, ctx, cond)? != 0),
                        None => Ok(true),
                    },
                    |s| step.map_or(Ok(()), |step| eval(s, ctx, step).map(drop)),
                );
            }
        }
        fast.flush_vars(session);
        if ran_any {
            fast.flush_meta(session, status);
        }
        return finished(session, status);
    }
    arith_for_slow(session, init, cond, step, body, ctx)
}

fn arith_for_slow(
    session: &mut Session,
    init: Option<&Arith>,
    cond: Option<&Arith>,
    step: Option<&Arith>,
    body: &[ListItem],
    ctx: &Ctx<'_>,
) -> Outcome {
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
        |s| step.map_or(Ok(()), |step| eval(s, ctx, step).map(drop)),
    )
}

enum CArith {
    Num(i64),
    Var(usize),
    Unary(UnaryOp, Box<CArith>),
    Binary(BinaryOp, Box<CArith>, Box<CArith>),
    Ternary(Box<CArith>, Box<CArith>, Box<CArith>),
    Assign {
        op: Option<BinaryOp>,
        slot: usize,
        value: Box<CArith>,
    },
    Step {
        increment: bool,
        prefix: bool,
        slot: usize,
    },
}

enum CStmt {
    Assign { slot: usize, expr: CArith },
    Arith(CArith),
}

#[derive(Clone, Copy)]
enum AccOp {
    Add,
    Sub,
    Mul,
    BitOr,
    BitAnd,
    BitXor,
}

impl AccOp {
    fn from_binary(op: BinaryOp) -> Option<Self> {
        match op {
            BinaryOp::Add => Some(Self::Add),
            BinaryOp::Sub => Some(Self::Sub),
            BinaryOp::Mul => Some(Self::Mul),
            BinaryOp::BitOr => Some(Self::BitOr),
            BinaryOp::BitAnd => Some(Self::BitAnd),
            BinaryOp::BitXor => Some(Self::BitXor),
            _ => None,
        }
    }

    fn is_commutative(self) -> bool {
        !matches!(self, Self::Sub)
    }

    fn apply(self, a: i64, b: i64) -> i64 {
        match self {
            Self::Add => a.wrapping_add(b),
            Self::Sub => a.wrapping_sub(b),
            Self::Mul => a.wrapping_mul(b),
            Self::BitOr => a | b,
            Self::BitAnd => a & b,
            Self::BitXor => a ^ b,
        }
    }
}

#[derive(Clone, Copy)]
enum CmpOp {
    Lt,
    Le,
    Gt,
    Ge,
}

impl CmpOp {
    fn from_binary(op: BinaryOp) -> Option<Self> {
        match op {
            BinaryOp::Lt => Some(Self::Lt),
            BinaryOp::Le => Some(Self::Le),
            BinaryOp::Gt => Some(Self::Gt),
            BinaryOp::Ge => Some(Self::Ge),
            _ => None,
        }
    }

    fn test(self, a: i64, b: i64) -> bool {
        match self {
            Self::Lt => a < b,
            Self::Le => a <= b,
            Self::Gt => a > b,
            Self::Ge => a >= b,
        }
    }
}

#[derive(Clone, Copy)]
struct AccLoop {
    dst: usize,
    op: AccOp,
    is_arith_cmd: bool,
}

impl AccLoop {
    fn from_for(fast: &FastLoop, loop_slot: usize) -> Option<Self> {
        let [stmt] = fast.body.as_slice() else {
            return None;
        };
        let (dst, op, is_arith_cmd) = match stmt {
            CStmt::Assign {
                slot,
                expr: CArith::Binary(op, a, b),
            } if *slot != loop_slot => {
                let op = AccOp::from_binary(*op)?;
                let matched = matches!(
                    (a.as_ref(), b.as_ref()),
                    (CArith::Var(x), CArith::Var(y)) if *x == *slot && *y == loop_slot
                ) || (op.is_commutative()
                    && matches!(
                        (a.as_ref(), b.as_ref()),
                        (CArith::Var(x), CArith::Var(y)) if *x == loop_slot && *y == *slot
                    ));
                if !matched {
                    return None;
                }
                (*slot, op, false)
            }
            CStmt::Arith(CArith::Assign {
                op: Some(op),
                slot,
                value,
            }) if *slot != loop_slot => {
                let op = AccOp::from_binary(*op)?;
                let CArith::Var(src) = value.as_ref() else {
                    return None;
                };
                if *src != loop_slot {
                    return None;
                }
                (*slot, op, true)
            }
            _ => return None,
        };
        Some(Self {
            dst,
            op,
            is_arith_cmd,
        })
    }
}

fn match_arith_acc_for(
    fast: &FastLoop,
    cond: Option<&CArith>,
    step: Option<&CArith>,
) -> Option<(usize, CmpOp, i64, i64, AccLoop)> {
    let CArith::Binary(op, lhs, rhs) = cond? else {
        return None;
    };
    let cmp = CmpOp::from_binary(*op)?;
    let (CArith::Var(i_slot), CArith::Num(limit)) = (lhs.as_ref(), rhs.as_ref()) else {
        return None;
    };
    let delta = match step? {
        CArith::Step {
            increment, slot, ..
        } if slot == i_slot => {
            if *increment {
                1
            } else {
                -1
            }
        }
        CArith::Assign {
            op: Some(BinaryOp::Add),
            slot,
            value,
        } if slot == i_slot => match value.as_ref() {
            CArith::Num(d) => *d,
            _ => return None,
        },
        CArith::Assign {
            op: Some(BinaryOp::Sub),
            slot,
            value,
        } if slot == i_slot => match value.as_ref() {
            CArith::Num(d) => d.wrapping_neg(),
            _ => return None,
        },
        _ => return None,
    };
    let acc_loop = AccLoop::from_for(fast, *i_slot)?;
    Some((*i_slot, cmp, *limit, delta, acc_loop))
}

struct CompiledArithFor {
    fast: FastLoop,
    init: Option<CArith>,
    cond: Option<CArith>,
    step: Option<CArith>,
}

struct FastLoop {
    names: Vec<Name>,
    slots: Vec<i64>,
    written: Vec<bool>,
    body: Vec<CStmt>,
    last_line: u32,
}

fn can_fast_loop(session: &Session) -> bool {
    session.traps.is_empty() && !session.options.errexit && !session.vars.has_isolated_frame()
}

fn line_at(source: &str, offset: usize) -> u32 {
    let end = offset.min(source.len());
    1 + source.as_bytes()[..end]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u32
}

fn parse_plain_i64(s: &str) -> Option<i64> {
    let bytes = s.as_bytes();
    if bytes.is_empty() {
        return None;
    }
    let (neg, digits) = match bytes[0] {
        b'-' => (true, &bytes[1..]),
        b'+' => (false, &bytes[1..]),
        _ => (false, bytes),
    };
    if digits.is_empty() || (digits.len() > 1 && digits[0] == b'0') {
        return None;
    }
    if digits.len() <= 18 {
        let mut acc: i64 = 0;
        for &b in digits {
            if !b.is_ascii_digit() {
                return None;
            }
            acc = acc * 10 + i64::from(b - b'0');
        }
        return Some(if neg { -acc } else { acc });
    }
    s.parse::<i64>().ok()
}

fn has_side_effect(expr: &CArith) -> bool {
    match expr {
        CArith::Num(_) | CArith::Var(_) => false,
        CArith::Unary(_, a) => has_side_effect(a),
        CArith::Binary(_, a, b) => has_side_effect(a) || has_side_effect(b),
        CArith::Ternary(a, b, c) => has_side_effect(a) || has_side_effect(b) || has_side_effect(c),
        CArith::Assign { .. } | CArith::Step { .. } => true,
    }
}

fn has_fallible(expr: &CArith) -> bool {
    match expr {
        CArith::Num(_) | CArith::Var(_) | CArith::Step { .. } => false,
        CArith::Unary(_, a) => has_fallible(a),
        CArith::Binary(BinaryOp::Div | BinaryOp::Rem | BinaryOp::Pow, _, _) => true,
        CArith::Binary(_, a, b) => has_fallible(a) || has_fallible(b),
        CArith::Ternary(a, b, c) => has_fallible(a) || has_fallible(b) || has_fallible(c),
        CArith::Assign { op, value, .. } => {
            matches!(op, Some(BinaryOp::Div | BinaryOp::Rem | BinaryOp::Pow)) || has_fallible(value)
        }
    }
}

fn safe_expr(expr: &CArith) -> bool {
    !(has_side_effect(expr) && has_fallible(expr))
}

fn pow_c(base: i64, exponent: i64) -> Result<i64, ()> {
    let Ok(mut exp) = u64::try_from(exponent) else {
        return Err(());
    };
    let (mut acc, mut square) = (1i64, base);
    while exp > 0 {
        if exp & 1 == 1 {
            acc = acc.wrapping_mul(square);
        }
        square = square.wrapping_mul(square);
        exp >>= 1;
    }
    Ok(acc)
}

fn binary_c(op: BinaryOp, a: i64, b: i64) -> Result<i64, ()> {
    match op {
        BinaryOp::Comma => Ok(b),
        BinaryOp::Or => Ok(i64::from(a != 0 || b != 0)),
        BinaryOp::And => Ok(i64::from(a != 0 && b != 0)),
        BinaryOp::BitOr => Ok(a | b),
        BinaryOp::BitXor => Ok(a ^ b),
        BinaryOp::BitAnd => Ok(a & b),
        BinaryOp::Eq => Ok(i64::from(a == b)),
        BinaryOp::Ne => Ok(i64::from(a != b)),
        BinaryOp::Lt => Ok(i64::from(a < b)),
        BinaryOp::Le => Ok(i64::from(a <= b)),
        BinaryOp::Gt => Ok(i64::from(a > b)),
        BinaryOp::Ge => Ok(i64::from(a >= b)),
        BinaryOp::Shl => Ok(a.wrapping_shl(b as u32)),
        BinaryOp::Shr => Ok(a.wrapping_shr(b as u32)),
        BinaryOp::Add => Ok(a.wrapping_add(b)),
        BinaryOp::Sub => Ok(a.wrapping_sub(b)),
        BinaryOp::Mul => Ok(a.wrapping_mul(b)),
        BinaryOp::Div if b == 0 => Err(()),
        BinaryOp::Div => Ok(a.wrapping_div(b)),
        BinaryOp::Rem if b == 0 => Err(()),
        BinaryOp::Rem => Ok(a.wrapping_rem(b)),
        BinaryOp::Pow => pow_c(a, b),
    }
}

fn eval_arith(expr: &CArith, slots: &mut [i64], written: &mut [bool]) -> Result<i64, ()> {
    match expr {
        CArith::Num(n) => Ok(*n),
        CArith::Var(idx) => Ok(slots[*idx]),
        CArith::Unary(op, inner) => {
            let v = eval_arith(inner, slots, written)?;
            Ok(match op {
                UnaryOp::Plus => v,
                UnaryOp::Minus => v.wrapping_neg(),
                UnaryOp::Not => i64::from(v == 0),
                UnaryOp::BitNot => !v,
            })
        }
        CArith::Binary(BinaryOp::And, a, b) => Ok(i64::from(
            eval_arith(a, slots, written)? != 0 && eval_arith(b, slots, written)? != 0,
        )),
        CArith::Binary(BinaryOp::Or, a, b) => Ok(i64::from(
            eval_arith(a, slots, written)? != 0 || eval_arith(b, slots, written)? != 0,
        )),
        CArith::Binary(op, a, b) => {
            let lhs = eval_arith(a, slots, written)?;
            let rhs = eval_arith(b, slots, written)?;
            binary_c(*op, lhs, rhs)
        }
        CArith::Ternary(cond, yes, no) => {
            if eval_arith(cond, slots, written)? != 0 {
                eval_arith(yes, slots, written)
            } else {
                eval_arith(no, slots, written)
            }
        }
        CArith::Assign { op, slot, value } => {
            let current = op.map(|_| slots[*slot]);
            let rhs = eval_arith(value, slots, written)?;
            let new = match (op, current) {
                (Some(op), Some(cur)) => binary_c(*op, cur, rhs)?,
                _ => rhs,
            };
            slots[*slot] = new;
            written[*slot] = true;
            Ok(new)
        }
        CArith::Step {
            increment,
            prefix,
            slot,
        } => {
            let old = slots[*slot];
            let new = if *increment {
                old.wrapping_add(1)
            } else {
                old.wrapping_sub(1)
            };
            slots[*slot] = new;
            written[*slot] = true;
            Ok(if *prefix { new } else { old })
        }
    }
}

impl FastLoop {
    fn new(last_line: u32) -> Self {
        Self {
            names: Vec::new(),
            slots: Vec::new(),
            written: Vec::new(),
            body: Vec::new(),
            last_line,
        }
    }

    fn compile_for(
        session: &Session,
        var: &Name,
        body: &[ListItem],
        source: &str,
    ) -> Option<(Self, usize)> {
        if !can_fast_loop(session) || body.is_empty() {
            return None;
        }
        let last = body.last()?;
        let mut fast = Self::new(line_at(source, last.pipeline.span.start));
        let loop_slot = fast.intern(session, var, true)?;
        fast.compile_body(session, body)?;
        Some((fast, loop_slot))
    }

    fn compile_arith_for(
        session: &Session,
        init: Option<&Arith>,
        cond: Option<&Arith>,
        step: Option<&Arith>,
        body: &[ListItem],
        source: &str,
    ) -> Option<CompiledArithFor> {
        if !can_fast_loop(session) || body.is_empty() {
            return None;
        }
        let last = body.last()?;
        let mut fast = Self::new(line_at(source, last.pipeline.span.start));
        let compile_opt = |fast: &mut Self, expr: Option<&Arith>| -> Option<Option<CArith>> {
            match expr {
                None => Some(None),
                Some(e) => {
                    let c = fast.compile_arith(session, e)?;
                    safe_expr(&c).then_some(Some(c))
                }
            }
        };
        let c_init = compile_opt(&mut fast, init)?;
        let c_cond = compile_opt(&mut fast, cond)?;
        let c_step = compile_opt(&mut fast, step)?;
        fast.compile_body(session, body)?;
        Some(CompiledArithFor {
            fast,
            init: c_init,
            cond: c_cond,
            step: c_step,
        })
    }

    fn intern(&mut self, session: &Session, name: &Name, allow_unset: bool) -> Option<usize> {
        if let Some(pos) = self.names.iter().position(|n| n == name) {
            return Some(pos);
        }
        if Vars::is_computed(name.as_str()) {
            return None;
        }
        let init = match session.vars.get(name.as_str()) {
            None => {
                if !allow_unset && session.options.nounset {
                    return None;
                }
                0
            }
            Some(var) => {
                if var.readonly || var.exported || var.case != CaseAttr::Plain {
                    return None;
                }
                match &var.value {
                    VarValue::Unset => {
                        if !allow_unset && session.options.nounset {
                            return None;
                        }
                        0
                    }
                    VarValue::Scalar(s) => {
                        let trimmed = s.trim();
                        if trimmed.is_empty() {
                            0
                        } else {
                            parse_plain_i64(trimmed)?
                        }
                    }
                    VarValue::Indexed(_) | VarValue::Assoc(_) => return None,
                }
            }
        };
        let idx = self.names.len();
        self.names.push(name.clone());
        self.slots.push(init);
        self.written.push(false);
        Some(idx)
    }

    fn compile_arith(&mut self, session: &Session, expr: &Arith) -> Option<CArith> {
        Some(match expr {
            Arith::Number(n) => CArith::Num(*n),
            Arith::Var(name) => CArith::Var(self.intern(session, name, false)?),
            Arith::Unary(op, inner) => {
                CArith::Unary(*op, Box::new(self.compile_arith(session, inner)?))
            }
            Arith::Binary(op, a, b) => CArith::Binary(
                *op,
                Box::new(self.compile_arith(session, a)?),
                Box::new(self.compile_arith(session, b)?),
            ),
            Arith::Ternary(c, y, n) => CArith::Ternary(
                Box::new(self.compile_arith(session, c)?),
                Box::new(self.compile_arith(session, y)?),
                Box::new(self.compile_arith(session, n)?),
            ),
            Arith::Assign { op, target, value } => {
                let Arith::Var(name) = target.as_ref() else {
                    return None;
                };
                let value = Box::new(self.compile_arith(session, value)?);
                let slot = self.intern(session, name, op.is_none())?;
                CArith::Assign {
                    op: *op,
                    slot,
                    value,
                }
            }
            Arith::Step {
                increment,
                prefix,
                target,
            } => {
                let Arith::Var(name) = target.as_ref() else {
                    return None;
                };
                let slot = self.intern(session, name, false)?;
                CArith::Step {
                    increment: *increment,
                    prefix: *prefix,
                    slot,
                }
            }
            Arith::Element { .. } | Arith::Param(_) | Arith::CommandSubst(_) | Arith::Expand(_) => {
                return None;
            }
        })
    }

    fn compile_body(&mut self, session: &Session, body: &[ListItem]) -> Option<()> {
        for item in body {
            if !matches!(item.op, None | Some(ListOp::Seq))
                || item.pipeline.negated
                || item.pipeline.timed.is_some()
            {
                return None;
            }
            match item.pipeline.commands.as_slice() {
                [Command::Simple(simple)]
                    if simple.words.is_empty() && simple.redirections.is_empty() =>
                {
                    let [assign] = simple.assignments.as_slice() else {
                        return None;
                    };
                    if assign.index.is_some() || assign.append {
                        return None;
                    }
                    let AssignValue::Scalar(word) = &assign.value else {
                        return None;
                    };
                    let expr = match word.parts.as_slice() {
                        [WordPart::Arith { expr, .. }] => {
                            let c = self.compile_arith(session, expr)?;
                            if !safe_expr(&c) {
                                return None;
                            }
                            c
                        }
                        [WordPart::Literal { text, .. }] => CArith::Num(parse_plain_i64(text)?),
                        _ => return None,
                    };
                    let slot = self.intern(session, &assign.name, true)?;
                    self.body.push(CStmt::Assign { slot, expr });
                }
                [Command::Compound(c)] if c.redirections.is_empty() => {
                    let CompoundKind::Arith(expr) = &c.kind else {
                        return None;
                    };
                    let expr = self.compile_arith(session, expr)?;
                    if !safe_expr(&expr) {
                        return None;
                    }
                    self.body.push(CStmt::Arith(expr));
                }
                _ => return None,
            }
        }
        Some(())
    }

    fn eval(&mut self, expr: &CArith) -> Result<i64, ()> {
        eval_arith(expr, &mut self.slots, &mut self.written)
    }

    fn run_body(&mut self) -> Result<Status, usize> {
        let mut status = Status::OK;
        for (idx, stmt) in self.body.iter().enumerate() {
            match stmt {
                CStmt::Assign { slot, expr } => {
                    let val =
                        eval_arith(expr, &mut self.slots, &mut self.written).map_err(|()| idx)?;
                    self.slots[*slot] = val;
                    self.written[*slot] = true;
                    status = Status::OK;
                }
                CStmt::Arith(expr) => {
                    let val =
                        eval_arith(expr, &mut self.slots, &mut self.written).map_err(|()| idx)?;
                    status = Status::from_success(val != 0);
                }
            }
        }
        Ok(status)
    }

    fn flush_vars(&self, session: &mut Session) {
        let mut buf = [0u8; 20];
        for (i, name) in self.names.iter().enumerate() {
            if self.written[i] {
                let _ = session
                    .vars
                    .set_scalar_str(name, decimal(self.slots[i], &mut buf));
            }
        }
    }

    fn flush_meta(&self, session: &mut Session, status: Status) {
        session.vars.set_last_arg("");
        session.vars.set_pipestatus(&[status]);
        session.last_status = status;
        session.vars.set_lineno(self.last_line);
    }

    fn flush(&self, session: &mut Session, status: Status) {
        self.flush_vars(session);
        self.flush_meta(session, status);
    }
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
