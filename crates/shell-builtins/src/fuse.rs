mod grep_rule;
mod ls_rule;

use shell_core::Session;
use shell_core::exec::{FusedStage, Run, Stage};
use shell_core::value::Value;

use crate::builtins::common::{GrepPlan, Window, parse_digits};
use crate::builtins::ls::{self, LsPlan};
use crate::builtins::slice::line_window;
use crate::builtins::{cat, grep};

pub(crate) enum Fused {
    Window(Window),
    Grep(GrepPlan),
    Ls(LsPlan),
    CatToJson,
    GrepFirst(u64),
}

impl FusedStage for Fused {
    fn run(&self, session: &mut Session, args: &[String], input: Value) -> Run {
        match self {
            Fused::Window(window) => cat::read(session, args, Some(*window), input),
            Fused::Grep(plan) => cat::grepped(session, args, plan),
            Fused::Ls(plan) => ls::run_fused(session, args, plan, input),
            Fused::CatToJson => cat::to_json(session, args),
            Fused::GrepFirst(most) => grep::first_matches(session, args, input, *most),
        }
    }

    fn uses_only_text(&self) -> bool {
        matches!(self, Fused::GrepFirst(_))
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
        (name, _) => {
            let window = line_window(name, builtin.signature(), stage.argv().get(1..)?)?;
            let rewrite = matches!(window, Window::From(_)).then_some(tail_all);
            (window, rewrite)
        }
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

fn limit_greps(stages: &mut [Stage<'_>]) {
    for at in 1..stages.len() {
        let (before, rest) = stages.split_at_mut(at);
        let (Some(stage), Some(next)) = (before.last_mut(), rest.first()) else {
            return;
        };
        if let Some(builtin) = stage.is_bare_builtin()
            && builtin.signature().name == "grep"
            && let Some((Window::First(most @ 1..), _)) = window_of(next)
            && grep::prints_lines(&stage.argv()[1..])
        {
            stage.set_fused(Box::new(Fused::GrepFirst(most)));
        }
    }
}

pub(crate) fn apply(stages: &mut [Stage<'_>]) {
    fuse_cat_and_ls(stages);
    limit_greps(stages);
}

fn fuse_cat_and_ls(stages: &mut [Stage<'_>]) {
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
