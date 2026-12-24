use super::*;

fn name(text: &str) -> Name {
    Name::parse(text).expect("valid name")
}

#[test]
fn isolated_frame_restores_every_touched_variable() {
    let mut vars = Vars::new();
    vars.set_scalar(&name("a"), "1".into()).expect("set");
    vars.push_frame(FrameKind::Isolated);
    vars.set_scalar(&name("a"), "2".into()).expect("set");
    vars.set_scalar(&name("b"), "new".into()).expect("set");
    vars.unset(&name("a")).expect("unset");
    vars.pop_frame();
    assert_eq!(vars.get_scalar("a"), Some("1"));
    assert_eq!(vars.get_scalar("b"), None);
}

#[test]
fn local_shadows_and_restores_the_outer_value() {
    let mut vars = Vars::new();
    vars.set_scalar(&name("x"), "outer".into()).expect("set");
    vars.push_function("f", None);
    vars.declare_local(&name("x")).expect("local");
    assert_eq!(vars.get_scalar("x"), None);
    vars.set_scalar(&name("x"), "inner".into()).expect("set");
    vars.pop_frame();
    assert_eq!(vars.get_scalar("x"), Some("outer"));
}

#[test]
fn readonly_blocks_assignment_and_unset() {
    let mut vars = Vars::new();
    vars.set_scalar(&name("r"), "1".into()).expect("set");
    vars.set_readonly(&name("r"));
    assert_eq!(
        vars.set_scalar(&name("r"), "2".into()),
        Err(VarError::Readonly("r".into()))
    );
    assert_eq!(vars.unset(&name("r")), Err(VarError::Readonly("r".into())));
}

#[test]
fn only_exported_scalars_reach_children() {
    let mut vars = Vars::new();
    vars.set_scalar(&name("hidden"), "1".into()).expect("set");
    vars.set_scalar(&name("shown"), "2".into()).expect("set");
    vars.set_exported(&name("shown"), true);
    let pairs = vars
        .exported_env()
        .expect("a modified environment is rebuilt");
    assert_eq!(pairs.len(), 1);
    assert_eq!(pairs[0].0, "shown");
}

#[test]
fn pipestatus_is_an_indexed_array() {
    let mut vars = Vars::new();
    vars.set_pipestatus(&[Status::from_code(3), Status::from_code(2), Status::OK]);
    let Some(Variable {
        value: VarValue::Indexed(map),
        ..
    }) = vars.get("PIPESTATUS")
    else {
        panic!("PIPESTATUS is an array");
    };
    assert_eq!(map.values().cloned().collect::<Vec<_>>(), ["3", "2", "0"]);
}

#[test]
fn negative_index_counts_from_the_end() {
    let mut vars = Vars::new();
    for i in 0..3 {
        vars.set_element(&name("a"), Key::Index(i), i.to_string(), false)
            .expect("set element");
    }
    assert_eq!(vars.resolve_index("a", -1), Some(2));
    assert_eq!(vars.resolve_index("a", -4), None);
}
