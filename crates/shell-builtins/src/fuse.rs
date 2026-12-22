mod grep_rule;
mod ls_rule;

use shell_core::Session;
use shell_core::exec::{FusedStage, Run, Stage};
use shell_core::value::Value;

use crate::builtins::cat;
use crate::builtins::common::{GrepPlan, Window, parse_digits};
use crate::builtins::ls::{self, LsPlan};

pub(crate) enum Fused {
    Window(Window),
    Grep(GrepPlan),
    Ls(LsPlan),
    CatToJson,
}

impl FusedStage for Fused {
    fn run(&self, session: &mut Session, args: &[String], input: Value) -> Run {
        match self {
            Fused::Window(window) => cat::read(session, args, Some(*window), input),
            Fused::Grep(plan) => cat::grepped(session, args, plan),
            Fused::Ls(plan) => ls::run_fused(session, args, plan, input),
            Fused::CatToJson => cat::to_json(session, args),
        }
    }
}

pub(super) fn is_plain_cat(stage: &Stage<'_>) -> bool {
    stage.builtin().is_some_and(|b| b.signature().name == "cat")
        && stage.is_plain_command()
        && stage.argv().len() > 1
        && stage.argv()[1..].iter().all(|a| !a.starts_with('-'))
}

fn window_of(stage: &Stage<'_>) -> Option<(Window, Option<&'static [&'static str]>)> {
    let builtin = stage.builtin()?;
    if stage.has_redirs() {
        return None;
    }
    let args: Vec<&str> = stage.argv().get(1..)?.iter().map(String::as_str).collect();
    let drop_none: &'static [&'static str] = &["0"];
    let tail_all: &'static [&'static str] = &["-n", "+1"];
    Some(match (builtin.signature().name, args.as_slice()) {
        ("first", []) => (Window::First(1), None),
        ("first", [n]) => (Window::First(parse_digits(n)?), None),
        ("last", []) => (Window::Last(1), None),
        ("last", [n]) => (Window::Last(parse_digits(n)?), None),
        ("skip", []) => (Window::From(2), Some(drop_none)),
        ("skip", [n]) => (
            Window::From(parse_digits(n)?.saturating_add(1)),
            Some(drop_none),
        ),
        ("head", []) => (Window::First(10), None),
        ("head", ["-n", n]) => (Window::First(parse_digits(n)?), None),
        ("tail", []) => (Window::Last(10), None),
        ("tail", ["-n", n]) => match n.strip_prefix('+') {
            Some(from) => (Window::From(parse_digits(from)?.max(1)), Some(tail_all)),
            None => (Window::Last(parse_digits(n)?), None),
        },
        _ => return None,
    })
}

fn absorb(next: &mut Stage<'_>) -> Option<Window> {
    let (window, rewrite) = window_of(next)?;
    if let Some(args) = rewrite {
        let argv = next.argv_mut();
        argv.truncate(1);
        argv.extend(args.iter().map(|a| (*a).to_string()));
    }
    Some(window)
}

fn is_to_json(stage: &Stage<'_>) -> bool {
    let args = stage.argv().get(1..).unwrap_or_default();
    stage.builtin().is_some_and(|b| b.signature().name == "to")
        && stage.has_no_env_or_assigns()
        && !stage.has_stdin_redir()
        && (args.is_empty() || (args.len() == 1 && args[0] == "json"))
}

pub(crate) fn apply(stages: &mut [Stage<'_>]) {
    ls_rule::apply(stages);
    if grep_rule::apply(stages) {
        return;
    }
    let [cat, next, ..] = stages else { return };
    if is_plain_cat(cat) {
        if is_to_json(next)
            && let Some(identity) = cat.builtin()
        {
            next.replace_builtin(identity, vec![cat.argv()[0].clone()]);
            cat.set_fused(Box::new(Fused::CatToJson));
            return;
        }
        if let Some(window) = absorb(next) {
            cat.set_fused(Box::new(Fused::Window(window)));
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/fuse.rs"]
mod tests;
