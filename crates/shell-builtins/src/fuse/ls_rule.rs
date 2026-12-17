use crate::builtins::{self, ls};
use crate::pipeline::{Kind, Stage};

fn name_of(stage: &Stage<'_>) -> Option<&'static str> {
    let Kind::Builtin(builtin) = &stage.kind else {
        return None;
    };
    let bare = stage.redirs.is_empty()
        && stage.env.is_empty()
        && stage.assigns.is_empty()
        && stage.arrays.is_empty()
        && stage.window.is_none()
        && !stage.then_exit;
    bare.then(|| builtin.signature().name)
}

fn fusable_stage(stage: &Stage<'_>) -> bool {
    name_of(stage).is_some_and(|name| ls::fuses_stage(name, &stage.argv[1..]))
}

pub(super) fn apply(stages: &mut [Stage<'_>]) {
    let Some((head, rest)) = stages.split_first_mut() else {
        return;
    };
    if name_of(head) != Some("ls") || !ls::fuses_args(&head.argv[1..]) {
        return;
    }
    let chain = rest.iter().take_while(|s| fusable_stage(s)).count();
    let rest = &mut rest[..chain];
    if !rest.iter().any(|s| name_of(s).is_some_and(ls::narrows)) {
        return;
    }
    let Some(identity) = builtins::lookup("skip") else {
        return;
    };
    for stage in rest {
        head.argv.push(ls::STAGE_BREAK.to_string());
        head.argv.push(stage.label().to_string());
        head.argv.extend(stage.argv.drain(1..));
        stage.kind = Kind::Builtin(identity);
        stage.argv = vec!["skip".to_string(), "0".to_string()];
    }
    head.kind = Kind::Builtin(&ls::FusedLs);
}
