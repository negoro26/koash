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
        a.fused().is_none() && a.argv().iter().eq(first.iter()) && b.argv().iter().eq(second.iter())
    })
}

#[test]
fn windows_are_carried_by_the_cat_stage() {
    let cases: [(&[&str], Window); 14] = [
        (&["last", "3"], Window::Last(3)),
        (&["last"], Window::Last(1)),
        (&["first", "4"], Window::First(4)),
        (&["head", "-n", "2"], Window::First(2)),
        (&["tail", "-n", "7"], Window::Last(7)),
        (&["tail"], Window::Last(10)),
        (&["skip", "5"], Window::From(6)),
        (&["tail", "-n", "+5"], Window::From(5)),
        (&["head", "-2"], Window::First(2)),
        (&["head", "-n2"], Window::First(2)),
        (&["head", "--lines=2"], Window::First(2)),
        (&["tail", "-7"], Window::Last(7)),
        (&["tail", "-n+5"], Window::From(5)),
        (&["tail", "--lines", "7"], Window::Last(7)),
    ];
    for (verb, window) in cases {
        let cat =
            fused(&["cat", "a", "b"], verb).map(|(cat, _)| (carried(&cat), cat.argv().to_vec()));
        let argv = ["cat", "a", "b"].map(String::from).to_vec();
        assert_eq!(cat, Some((Some(window), argv)), "{verb:?}");
    }
}

#[test]
fn skip_windows_leave_an_identity_stage_behind() {
    let skip = fused(&["cat", "a"], &["skip", "5"]).map(|(_, next)| next.argv().to_vec());
    assert_eq!(skip, Some(vec!["skip".to_string(), "0".to_string()]));
    let tail = fused(&["cat", "a"], &["tail", "-n", "+5"]).map(|(_, next)| next.argv().to_vec());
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
