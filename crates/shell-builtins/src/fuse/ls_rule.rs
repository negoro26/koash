use shell_core::exec::{Builtin, Stage};

use super::Fused;
use crate::builtins::{self, ls};

fn bare(stage: &Stage<'_>) -> Option<&'static dyn Builtin> {
    stage.is_bare_builtin()
}

fn fusable(stage: &Stage<'_>) -> Option<&'static dyn Builtin> {
    bare(stage).filter(|b| ls::fuses_stage(b.signature().name, &stage.argv()[1..]))
}

pub(super) fn apply(stages: &mut [Stage<'_>]) {
    let Some((head, rest)) = stages.split_first_mut() else {
        return;
    };
    if bare(head).is_none_or(|b| b.signature().name != "ls") || !ls::fuses_args(&head.argv()[1..]) {
        return;
    }
    let builtins: Vec<_> = rest.iter().map_while(|s| fusable(s)).collect();
    if !builtins.iter().any(|b| ls::narrows(b.signature().name)) {
        return;
    }
    let Some(identity) = builtins::lookup("skip") else {
        return;
    };
    let chain = builtins
        .into_iter()
        .zip(rest)
        .map(|(builtin, stage)| {
            let args = stage.argv_mut().drain(1..).collect();
            stage.replace_builtin(identity, vec!["skip".to_string(), "0".to_string()]);
            (builtin, args)
        })
        .collect();
    head.set_fused(Box::new(Fused::Ls(ls::LsPlan { chain })));
}
