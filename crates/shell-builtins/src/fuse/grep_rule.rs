use shell_core::exec::Stage;

use super::{Fused, absorb, is_plain_cat, window_of};
use crate::builtins::common::{GrepPlan, Pattern, Window};

fn is_plain_grep(stage: &Stage<'_>) -> bool {
    stage
        .builtin()
        .is_some_and(|b| b.signature().name == "grep")
        && stage.is_plain_command()
}

fn plan(args: &[String]) -> Option<GrepPlan> {
    let (pattern, flags) = args.split_last()?;
    if pattern.starts_with('-') {
        return None;
    }
    let mut plan = GrepPlan {
        pattern: Pattern {
            text: pattern.clone(),
            ignore_case: false,
            fixed: false,
            extended: false,
            word: false,
        },
        invert: false,
        count: false,
        window: Window::From(1),
    };
    for flag in flags {
        match flag.strip_prefix("--") {
            Some("ignore-case") => plan.pattern.ignore_case = true,
            Some("fixed-strings") => plan.pattern.fixed = true,
            Some("word-regexp") => plan.pattern.word = true,
            Some("count") => plan.count = true,
            Some("invert-match") => plan.invert = true,
            Some("extended-regexp" | "perl-regexp") => plan.pattern.extended = true,
            Some("basic-regexp") => plan.pattern.extended = false,
            Some("line-number" | "with-filename") => {}
            Some(_) => return None,
            None => {
                let shorts = flag.strip_prefix('-').filter(|s| !s.is_empty())?;
                for short in shorts.chars() {
                    match short {
                        'i' => plan.pattern.ignore_case = true,
                        'F' => plan.pattern.fixed = true,
                        'w' => plan.pattern.word = true,
                        'c' => plan.count = true,
                        'v' => plan.invert = true,
                        'E' | 'P' => plan.pattern.extended = true,
                        'G' => plan.pattern.extended = false,
                        'n' | 'H' => {}
                        _ => return None,
                    }
                }
            }
        }
    }
    Some(plan)
}

pub(super) fn apply(stages: &mut [Stage<'_>]) -> bool {
    let [cat, grep, rest @ ..] = stages else {
        return false;
    };
    if !is_plain_cat(cat) || !is_plain_grep(grep) {
        return false;
    }
    let (Some(mut plan), Some(identity)) = (plan(&grep.argv()[1..]), cat.builtin()) else {
        return false;
    };
    if plan.pattern.matcher().is_err() {
        return false;
    }
    if !plan.count
        && let Some(next) = rest.first_mut()
        && window_of(next).is_some_and(|(window, _)| !window.is_empty())
        && let Some(window) = absorb(next)
    {
        plan.window = window;
    }
    grep.replace_builtin(identity, vec![cat.argv()[0].clone()]);
    cat.set_fused(Box::new(Fused::Grep(plan)));
    true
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

    fn fuses(grep: &[&str]) -> Option<bool> {
        let mut stages = [stage(&["cat", "a"])?, stage(grep)?];
        let applied = apply(&mut stages);
        let is_grep = stages[0]
            .fused()
            .and_then(|f| (f as &dyn Any).downcast_ref::<Fused>())
            .is_some_and(|f| matches!(f, Fused::Grep(_)));
        Some(applied && is_grep)
    }

    fn window(words: &[&str]) -> Option<Window> {
        let mut stages = [
            stage(&["cat", "a"])?,
            stage(&["grep", words[0]])?,
            stage(&words[1..])?,
        ];
        apply(&mut stages);
        let fused = (stages[0].fused()? as &dyn Any).downcast_ref::<Fused>()?;
        match fused {
            Fused::Grep(plan) => Some(plan.window),
            _ => None,
        }
    }

    #[test]
    fn only_row_preserving_greps_fuse() {
        assert_eq!(fuses(&["grep", "x"]), Some(true));
        assert_eq!(fuses(&["grep", "-ivwFc", "x"]), Some(true));
        assert_eq!(
            fuses(&["grep", "--count", "--invert-match", "x"]),
            Some(true)
        );
        for shape in [
            &["grep", "-q", "x"][..],
            &["grep", "-l", "x"],
            &["grep", "-r", "x"],
            &["grep", "--include", "*.c", "x"],
            &["grep", "x", "b"],
            &["grep", "-"],
            &["grep", "--", "-x"],
            &["grep", "-i"],
            &["grep", "\\("],
        ] {
            assert_eq!(fuses(shape), Some(false), "{shape:?}");
        }
    }

    #[test]
    fn a_trailing_window_folds_into_the_plan_unless_counting() {
        assert_eq!(window(&["x", "first", "3"]), Some(Window::First(3)));
        assert_eq!(window(&["x", "skip", "2"]), Some(Window::From(3)));
        assert_eq!(window(&["x", "sort-by", "file"]), Some(Window::From(1)));
    }

    #[test]
    fn a_window_that_keeps_nothing_stays_out_of_the_plan() {
        assert_eq!(window(&["x", "first", "0"]), Some(Window::From(1)));
        assert_eq!(window(&["x", "last", "0"]), Some(Window::From(1)));
        assert_eq!(window(&["x", "head", "-n", "0"]), Some(Window::From(1)));
    }
}
