mod grep_rule;
mod ls_rule;

use shell_core::Session;
use shell_core::exec::{FusedStage, Run, Stage};
use shell_core::value::Value;

use crate::builtins::cat;
use crate::builtins::common::{GrepPlan, Window};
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

fn count(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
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
        ("first", [n]) => (Window::First(count(n)?), None),
        ("last", []) => (Window::Last(1), None),
        ("last", [n]) => (Window::Last(count(n)?), None),
        ("skip", []) => (Window::From(2), Some(drop_none)),
        ("skip", [n]) => (Window::From(count(n)?.saturating_add(1)), Some(drop_none)),
        ("head", []) => (Window::First(10), None),
        ("head", ["-n", n]) => (Window::First(count(n)?), None),
        ("tail", []) => (Window::Last(10), None),
        ("tail", ["-n", n]) => match n.strip_prefix('+') {
            Some(from) => (Window::From(count(from)?.max(1)), Some(tail_all)),
            None => (Window::Last(count(n)?), None),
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
mod tests {
    use std::any::Any;

    use super::*;
    use crate::builtins::lookup;

    fn stage(words: &[&str]) -> Option<Stage<'static>> {
        let argv: Vec<String> = words.iter().map(|w| (*w).to_string()).collect();
        Some(Stage::for_builtin(lookup(words[0])?, argv))
    }

    fn fused(first: &[&str], second: &[&str]) -> Option<(Stage<'static>, Stage<'static>)> {
        let mut stages = [stage(first)?, stage(second)?];
        apply(&mut stages);
        let [a, b] = stages;
        Some((a, b))
    }

    fn carried(stage: &Stage<'_>) -> Option<Window> {
        let fused = (stage.fused()? as &dyn Any).downcast_ref::<Fused>()?;
        match fused {
            Fused::Window(window) => Some(*window),
            _ => None,
        }
    }

    fn unchanged(first: &[&str], second: &[&str]) -> bool {
        fused(first, second).is_some_and(|(a, b)| {
            a.fused().is_none()
                && a.argv().iter().eq(first.iter())
                && b.argv().iter().eq(second.iter())
        })
    }

    #[test]
    fn windows_are_carried_by_the_cat_stage() {
        let cases: [(&[&str], Window); 8] = [
            (&["last", "3"], Window::Last(3)),
            (&["last"], Window::Last(1)),
            (&["first", "4"], Window::First(4)),
            (&["head", "-n", "2"], Window::First(2)),
            (&["tail", "-n", "7"], Window::Last(7)),
            (&["tail"], Window::Last(10)),
            (&["skip", "5"], Window::From(6)),
            (&["tail", "-n", "+5"], Window::From(5)),
        ];
        for (verb, window) in cases {
            let cat = fused(&["cat", "a", "b"], verb)
                .map(|(cat, _)| (carried(&cat), cat.argv().to_vec()));
            let argv = ["cat", "a", "b"].map(String::from).to_vec();
            assert_eq!(cat, Some((Some(window), argv)), "{verb:?}");
        }
    }

    #[test]
    fn skip_windows_leave_an_identity_stage_behind() {
        let skip = fused(&["cat", "a"], &["skip", "5"]).map(|(_, next)| next.argv().to_vec());
        assert_eq!(skip, Some(vec!["skip".to_string(), "0".to_string()]));
        let tail =
            fused(&["cat", "a"], &["tail", "-n", "+5"]).map(|(_, next)| next.argv().to_vec());
        let want = ["tail", "-n", "+1"].map(String::from).to_vec();
        assert_eq!(tail, Some(want));
    }

    #[test]
    fn only_row_preserving_cat_pipelines_fuse() {
        assert!(unchanged(&["cat", "-r", "a"], &["last", "3"]));
        assert!(unchanged(&["cat", "-", "a"], &["last", "3"]));
        assert!(unchanged(&["cat"], &["last", "3"]));
        assert!(unchanged(&["cat", "a"], &["last", "x"]));
        assert!(unchanged(&["cat", "a"], &["last", "3", "4"]));
        assert!(unchanged(&["cat", "a"], &["head", "-c", "4"]));
        assert!(unchanged(&["cat", "a"], &["tail", "-n", "+"]));
        assert!(unchanged(&["cat", "a"], &["count"]));
        assert!(unchanged(&["echo", "a"], &["last", "3"]));
    }
}
