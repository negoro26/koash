use shell_core::exec::Stage;

use super::{Fused, absorb, is_plain_cat, window_of};
use crate::builtins::grep::stream_plan;

fn is_plain_grep(stage: &Stage<'_>) -> bool {
    stage
        .builtin()
        .is_some_and(|b| b.signature().name == "grep")
        && stage.is_plain_command()
}

pub(super) fn apply(stages: &mut [Stage<'_>]) -> bool {
    let [cat, grep, rest @ ..] = stages else {
        return false;
    };
    if !is_plain_cat(cat) || !is_plain_grep(grep) {
        return false;
    }
    let (Some(mut plan), Some(identity)) = (stream_plan(&grep.argv()[1..]), cat.builtin()) else {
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
