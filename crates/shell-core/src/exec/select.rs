use unicode_width::UnicodeWidthStr;

use crate::Session;
use crate::value::{Status, Value};
use shell_syntax::ast::{ListItem, Name, Word};

use super::compound::{assign_loop_var, finished, iterate};
use super::pipeline::{Ctx, Outcome, Run, expand};
use super::sink::Sink;

const SCREEN: usize = 80;
const TAB: usize = 8;

fn digits(number: usize) -> usize {
    number.to_string().len()
}

fn indent(out: &mut String, mut from: usize, to: usize) {
    while from < to {
        if to / TAB > from / TAB {
            out.push('\t');
            from += TAB - from % TAB;
        } else {
            out.push(' ');
            from += 1;
        }
    }
}

fn menu(items: &[String], screen: usize) -> String {
    let count = items.len();
    let widest = items.iter().map(|item| item.width()).max().unwrap_or(0);
    let column = widest + digits(count) + 4;
    let across = (screen / column).max(1);
    let mut rows = count.div_ceil(across);
    if rows == 1 {
        rows = count;
    }
    let mut out = String::new();
    for row in 0..rows {
        let mut at = 0;
        for (index, item) in items.iter().enumerate().skip(row).step_by(rows) {
            let size = digits(if index == row { rows } else { count });
            out.push_str(&format!("{:size$}) {item}", index + 1));
            if index + rows < count {
                indent(&mut out, at + size + 2 + item.width(), at + column);
                at += column;
            }
        }
        out.push('\n');
    }
    out
}

fn ask(session: &mut Session, ctx: &Ctx<'_>, items: &[String], fresh: bool) -> Option<String> {
    let read = ctx.registry.lookup("read")?;
    let mut shown = fresh;
    loop {
        let sink = Sink::from_fds(&session.fds, ctx.terminal);
        let mut text = String::new();
        if shown {
            let screen = session.vars.get_scalar("COLUMNS");
            let screen = screen.and_then(|text| text.parse().ok()).unwrap_or(SCREEN);
            text = menu(items, screen);
        }
        text.push_str(session.vars.get_scalar("PS3").unwrap_or("#? "));
        sink.stderr(text.into_bytes());
        let ran = read.run(session, &[], Value::Empty);
        let reports = session.take_reports();
        for diag in ran
            .iter()
            .flat_map(|_| &reports.diags)
            .chain(ran.as_ref().err())
        {
            sink.diag(diag);
        }
        if ran.is_err() || !reports.status.is_ok() {
            sink.stdout(b"\n".to_vec());
            return None;
        }
        let reply = session.vars.get_scalar("REPLY").unwrap_or("");
        if !reply.is_empty() {
            let number = reply.trim().parse::<usize>().ok();
            let chosen = number.and_then(|n| n.checked_sub(1));
            let chosen = chosen.and_then(|at| items.get(at));
            return Some(chosen.cloned().unwrap_or_default());
        }
        shown = true;
    }
}

#[inline(never)]
pub(super) fn run(
    session: &mut Session,
    ctx: &Ctx<'_>,
    var: &Name,
    words: Option<&[Word]>,
    body: &[ListItem],
) -> Outcome {
    let expanded: Run<_> = match words {
        None => Ok((session.vars.positional().to_vec(), None)),
        Some(words) => expand(session, ctx, true, |e| {
            let items = e.words(words)?;
            Ok((items, Some(e.take_lease())))
        }),
    };
    let (items, _lease) = match expanded {
        Ok(held) => held,
        Err(out) => return out,
    };
    if items.is_empty() {
        return finished(session, Status::OK);
    }
    let mut fresh = true;
    iterate(
        session,
        ctx,
        body,
        |s| {
            let shown = fresh || s.vars.get_scalar("REPLY").is_some_and(str::is_empty);
            fresh = false;
            match ask(s, ctx, &items, shown) {
                Some(choice) => assign_loop_var(s, var, &choice, ctx).map(|()| true),
                None => Err(finished(s, Status::FAILURE)),
            }
        },
        |_| Ok(()),
    )
}
