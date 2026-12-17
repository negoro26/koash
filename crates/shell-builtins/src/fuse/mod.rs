mod grep_rule;
mod ls_rule;

use shell_kernel::Session;
use shell_value::Value;

use crate::builtin::Run;
use crate::builtins::cat;
use crate::builtins::common::{GrepPlan, Window};
use crate::builtins::ls::{self, LsPlan};
use crate::pipeline::{Kind, Stage};

pub(crate) enum Fused {
    Window(Window),
    Grep(GrepPlan),
    Ls(LsPlan),
}

pub(crate) fn run(session: &mut Session, fused: &Fused, args: &[String], input: Value) -> Run {
    match fused {
        Fused::Window(window) => cat::read(session, args, Some(*window), input),
        Fused::Grep(plan) => cat::grepped(session, args, plan),
        Fused::Ls(plan) => ls::run_fused(session, args, plan, input),
    }
}

fn count(text: &str) -> Option<u64> {
    if text.is_empty() || !text.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    text.parse().ok()
}

pub(super) fn is_plain_cat(stage: &Stage<'_>) -> bool {
    matches!(&stage.kind, Kind::Builtin(b) if b.signature().name == "cat")
        && stage.redirs.is_empty()
        && stage.env.is_empty()
        && stage.assigns.is_empty()
        && stage.arrays.is_empty()
        && stage.argv.len() > 1
        && stage.argv[1..].iter().all(|a| !a.starts_with('-'))
}

fn window_of(stage: &Stage<'_>) -> Option<(Window, Option<&'static [&'static str]>)> {
    let Kind::Builtin(builtin) = &stage.kind else {
        return None;
    };
    if !stage.redirs.is_empty() {
        return None;
    }
    let args: Vec<&str> = stage.argv.get(1..)?.iter().map(String::as_str).collect();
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
        next.argv.truncate(1);
        next.argv.extend(args.iter().map(|a| (*a).to_string()));
    }
    Some(window)
}

pub(crate) fn apply(stages: &mut [Stage<'_>]) {
    ls_rule::apply(stages);
    if grep_rule::apply(stages) {
        return;
    }
    let [cat, next, ..] = stages else { return };
    if is_plain_cat(cat) {
        cat.fused = absorb(next).map(Fused::Window);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::builtins::lookup;

    fn stage(words: &[&str]) -> Option<Stage<'static>> {
        let argv: Vec<String> = words.iter().map(|w| (*w).to_string()).collect();
        Some(Stage::new(Kind::Builtin(lookup(words[0])?), argv))
    }

    fn fused(first: &[&str], second: &[&str]) -> Option<(Stage<'static>, Stage<'static>)> {
        let mut stages = [stage(first)?, stage(second)?];
        apply(&mut stages);
        let [a, b] = stages;
        Some((a, b))
    }

    fn carried(stage: &Stage<'_>) -> Option<Window> {
        match stage.fused {
            Some(Fused::Window(window)) => Some(window),
            _ => None,
        }
    }

    fn unchanged(first: &[&str], second: &[&str]) -> bool {
        fused(first, second).is_some_and(|(a, b)| {
            a.fused.is_none() && a.argv.iter().eq(first.iter()) && b.argv.iter().eq(second.iter())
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
            let cat = fused(&["cat", "a", "b"], verb).map(|(cat, _)| (carried(&cat), cat.argv));
            let argv = ["cat", "a", "b"].map(String::from).to_vec();
            assert_eq!(cat, Some((Some(window), argv)), "{verb:?}");
        }
    }

    #[test]
    fn skip_windows_leave_an_identity_stage_behind() {
        let skip = fused(&["cat", "a"], &["skip", "5"]).map(|(_, next)| next.argv);
        assert_eq!(skip, Some(vec!["skip".to_string(), "0".to_string()]));
        let tail = fused(&["cat", "a"], &["tail", "-n", "+5"]).map(|(_, next)| next.argv);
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
