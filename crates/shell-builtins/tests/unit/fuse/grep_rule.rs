use std::any::Any;

use super::*;
use crate::builtins::common::Window;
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
        &["grep", "-"][..],
        &["grep", "--", "-x"],
        &["grep", "x", "-i"],
        &["grep", "--ignore-case", "-Fv", "x"],
    ] {
        assert_eq!(fuses(shape), Some(true), "{shape:?}");
    }
    for shape in [
        &["grep", "-q", "x"][..],
        &["grep", "-l", "x"],
        &["grep", "-r", "x"],
        &["grep", "--include", "*.c", "x"],
        &["grep", "x", "b"],
        &["grep", "-n", "x"],
        &["grep", "-H", "x"],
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
