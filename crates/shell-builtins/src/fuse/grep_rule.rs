use super::{absorb, is_plain_cat};
use crate::builtins::common::{GrepPlan, Window};
use crate::pipeline::{Kind, Stage};

fn is_plain_grep(stage: &Stage<'_>) -> bool {
    matches!(&stage.kind, Kind::Builtin(b) if b.signature().name == "grep")
        && stage.redirs.is_empty()
        && stage.env.is_empty()
        && stage.assigns.is_empty()
        && stage.arrays.is_empty()
}

fn plan(args: &[String]) -> Option<GrepPlan> {
    let (pattern, flags) = args.split_last()?;
    if pattern.starts_with('-') {
        return None;
    }
    let mut plan = GrepPlan {
        pattern: pattern.clone(),
        ignore_case: false,
        fixed: false,
        word: false,
        invert: false,
        count: false,
        window: Window::From(1),
    };
    for flag in flags {
        match flag.strip_prefix("--") {
            Some("ignore-case") => plan.ignore_case = true,
            Some("fixed-strings") => plan.fixed = true,
            Some("word-regexp") => plan.word = true,
            Some("count") => plan.count = true,
            Some("invert-match") => plan.invert = true,
            Some("line-number" | "extended-regexp" | "with-filename") => {}
            Some(_) => return None,
            None => {
                let shorts = flag.strip_prefix('-').filter(|s| !s.is_empty())?;
                for short in shorts.chars() {
                    match short {
                        'i' => plan.ignore_case = true,
                        'F' => plan.fixed = true,
                        'w' => plan.word = true,
                        'c' => plan.count = true,
                        'v' => plan.invert = true,
                        'n' | 'E' | 'H' => {}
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
    let (Some(mut plan), Kind::Builtin(identity)) = (plan(&grep.argv[1..]), &cat.kind) else {
        return false;
    };
    if plan.matcher().is_err() {
        return false;
    }
    if !plan.count
        && let Some(window) = rest.first_mut().and_then(absorb)
    {
        plan.window = window;
    }
    grep.kind = Kind::Builtin(*identity);
    grep.argv = vec![cat.argv[0].clone()];
    cat.grep = Some(plan);
    true
}
