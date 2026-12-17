use super::Fused;
use crate::builtin::Builtin;
use crate::builtins::{self, ls};
use crate::pipeline::{Kind, Stage};

fn bare(stage: &Stage<'_>) -> Option<&'static dyn Builtin> {
    let Kind::Builtin(builtin) = &stage.kind else {
        return None;
    };
    let bare = stage.redirs.is_empty()
        && stage.env.is_empty()
        && stage.assigns.is_empty()
        && stage.arrays.is_empty()
        && stage.fused.is_none()
        && !stage.then_exit;
    bare.then_some(*builtin)
}

fn fusable(stage: &Stage<'_>) -> Option<&'static dyn Builtin> {
    bare(stage).filter(|b| ls::fuses_stage(b.signature().name, &stage.argv[1..]))
}

pub(super) fn apply(stages: &mut [Stage<'_>]) {
    let Some((head, rest)) = stages.split_first_mut() else {
        return;
    };
    if bare(head).is_none_or(|b| b.signature().name != "ls") || !ls::fuses_args(&head.argv[1..]) {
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
            let args = stage.argv.drain(1..).collect();
            stage.kind = Kind::Builtin(identity);
            stage.argv = vec!["skip".to_string(), "0".to_string()];
            (builtin, args)
        })
        .collect();
    head.fused = Some(Fused::Ls(ls::LsPlan { chain }));
}
