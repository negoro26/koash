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
#[path = "../../tests/unit/fuse/grep_rule.rs"]
mod tests;
