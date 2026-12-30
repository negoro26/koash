#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use nix::fcntl::OFlag;
use shell_core::{
    ChildGroup, Confinement, ExternalSpec, Refusal, SandboxPolicy, Session, spawn_external,
};
use shell_syntax::ast::Name;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("koa-sandbox-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn confined(root: &Path, dry_run: bool) -> SandboxPolicy {
    SandboxPolicy {
        allow_network: false,
        write_access: vec![root.to_path_buf()].into(),
        dry_run,
    }
}

fn confine(
    session: &mut Session,
    policy: &SandboxPolicy,
) -> Result<(), shell_core::value::StructuredDiagnostic> {
    session.set_ceiling(Confinement::pin(policy, session.origin())?);
    Ok(())
}

fn create(session: &mut Session, path: &Path) -> bool {
    session
        .gate()
        .and_then(|gate| gate.at(path))
        .is_ok_and(|place| place.open(OFlag::O_WRONLY | OFlag::O_CREAT, 0o644).is_ok())
}

#[test]
fn writes_cannot_escape_the_writable_root_through_links_or_dotdot() {
    let root = scratch("escape");
    let inside = root.join("box");
    let sub = inside.join("sub");
    let outside = root.join("outside");
    std::fs::create_dir_all(&sub).unwrap();
    std::fs::create_dir_all(&outside).unwrap();
    symlink(&outside, inside.join("link_out")).unwrap();
    symlink(outside.join("newfile"), inside.join("dangling")).unwrap();
    symlink("../../outside/rel_new", sub.join("rel_dangling")).unwrap();
    symlink("sub", inside.join("link_in")).unwrap();
    symlink(&sub, inside.join("abs_in")).unwrap();
    symlink(inside.join("loop_b"), inside.join("loop_a")).unwrap();
    symlink(inside.join("loop_a"), inside.join("loop_b")).unwrap();
    let mut session = Session::new(false).unwrap();
    confine(&mut session, &confined(&inside, false)).unwrap();

    assert!(!create(&mut session, &inside.join("link_out/pwned")));
    assert!(!create(&mut session, &inside.join("dangling")));
    assert!(!create(&mut session, &sub.join("rel_dangling")));
    assert!(!create(&mut session, &inside.join("../outside/x")));
    assert!(!create(&mut session, &inside.join("abs_in/refused.txt")));
    assert!(!create(&mut session, &inside.join("loop_a")));
    assert!(!create(&mut session, &outside.join("direct")));
    assert_eq!(std::fs::read_dir(&outside).unwrap().count(), 0);

    assert!(create(&mut session, &inside.join("link_in/ok.txt")));
    assert!(create(&mut session, &sub.join("new.txt")));
    assert!(create(&mut session, &inside.join("sub/../fresh.txt")));
    assert!(sub.join("ok.txt").exists() && inside.join("fresh.txt").exists());

    confine(&mut session, &confined(&inside, true)).unwrap();
    assert!(!create(&mut session, &sub.join("again.txt")));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_root_held_open_for_the_exec_keeps_pointing_at_the_same_directory() {
    let root = scratch("pinned");
    let (first, other) = (root.join("first"), root.join("other"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let mut session = Session::new(false).unwrap();
    confine(&mut session, &confined(&first, false)).unwrap();
    let gate = session.gate().unwrap();
    std::fs::rename(&first, root.join("moved")).unwrap();
    symlink(&other, &first).unwrap();
    let place = gate.at(&first.join("f")).unwrap();
    assert!(place.open(OFlag::O_WRONLY | OFlag::O_CREAT, 0o644).is_ok());
    assert!(root.join("moved/f").exists());
    assert!(!other.join("f").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_missing_writable_root_refuses_the_exec_instead_of_being_ignored() {
    let root = scratch("missing");
    let session = Session::new(false).unwrap();
    assert!(Confinement::pin(&confined(&root.join("nope"), false), session.origin()).is_err());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn only_confinement_the_kernel_cannot_give_is_refused() {
    let writes = SandboxPolicy {
        write_access: vec![PathBuf::from("/tmp")].into(),
        ..SandboxPolicy::default()
    };
    let network = SandboxPolicy {
        allow_network: false,
        ..SandboxPolicy::default()
    };
    let unrestricted = SandboxPolicy::default();
    assert!(unrestricted.enforceable_at(None).is_ok());
    assert!(writes.enforceable_at(None).is_err());
    assert!(
        writes
            .enforceable_at(Some(2))
            .unwrap_err()
            .contains("truncate")
    );
    assert!(writes.enforceable_at(Some(3)).is_ok());
    assert!(
        network
            .enforceable_at(Some(3))
            .unwrap_err()
            .contains("allow_network")
    );
    assert!(network.enforceable_at(Some(4)).is_ok());
}

#[test]
fn undo_checks_the_sandbox_and_refuses_over_external_edits_unless_forced() {
    let root = scratch("undo");
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    std::fs::write(&a, "v0\n").unwrap();
    std::fs::write(&b, "b0\n").unwrap();
    let mut session = Session::new(false).unwrap();
    session.cwd = root.clone().into();
    session.begin_tx("edit-both");
    session.record_preimage(&a);
    session.record_preimage(&b);
    std::fs::write(&a, "v1\n").unwrap();
    std::fs::write(&b, "b1\n").unwrap();
    session.finish_tx();

    session.mark_opaque("pytest".to_string());
    std::fs::write(&b, "external\n").unwrap();
    assert!(session.undo_last(false).is_err());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "external\n");

    confine(&mut session, &confined(&root, true)).unwrap();
    assert!(session.undo_last(true).is_err());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");

    confine(&mut session, &confined(&root, false)).unwrap();
    assert!(session.undo_last(true).is_ok());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v0\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b0\n");

    confine(&mut session, &confined(&root, true)).unwrap();
    assert!(session.redo_last(false).is_err());
    confine(&mut session, &confined(&root, false)).unwrap();
    assert!(session.redo_last(false).is_ok());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_detached_child_inherits_the_policy_but_a_client_snapshot_never_sets_one() {
    let root = scratch("handoff");
    let mut parent = Session::new(false).unwrap();
    confine(&mut parent, &confined(&root, true)).unwrap();

    let mut wire = Vec::new();
    parent.handoff().write_to(&mut wire).unwrap();
    let mut child = Session::new(false).unwrap();
    child
        .adopt_handoff(shell_core::SessionSnapshot::read_from(wire.as_slice()).unwrap())
        .unwrap();
    assert!(child.sandbox().dry_run && !child.sandbox().allow_network);
    assert_eq!(child.sandbox().write_access, vec![root.clone()].into());

    let mut offered = Vec::new();
    parent.snapshot().write_to(&mut offered).unwrap();
    assert!(
        !String::from_utf8(offered)
            .unwrap()
            .contains("writable_paths")
    );
    let mut forged = Vec::new();
    parent.handoff().write_to(&mut forged).unwrap();
    let restored =
        Session::restore(shell_core::SessionSnapshot::read_from(forged.as_slice()).unwrap());
    assert!(!restored.sandbox().restricted());
    std::fs::remove_dir_all(&root).unwrap();
}
#[test]
fn a_fork_image_carries_the_ceiling_and_the_taint_through_the_wire() {
    let root = scratch("fork-image");
    let mut parent = Session::new(false).unwrap();
    let ceiling = Confinement::pin(&confined(&root, false), parent.origin()).unwrap();
    parent.set_ceiling(ceiling.clone());
    parent.taint = shell_core::value::TaintLevel::UntrustedExternal;
    parent
        .vars
        .set_scalar(&Name::parse("KEPT").unwrap(), "value".to_string())
        .unwrap();
    std::sync::Arc::make_mut(&mut parent.seen_secrets).remember([b"a-departed-secret".as_slice()]);

    let wire = serde_json::to_vec(&parent.fork_image(true)).unwrap();
    let child = Session::from_fork_image(serde_json::from_slice(&wire).unwrap(), ceiling.clone());

    assert_eq!(child.sandbox().write_access, parent.sandbox().write_access);
    assert!(!child.sandbox().allow_network);
    assert_eq!(
        child.taint,
        shell_core::value::TaintLevel::UntrustedExternal
    );
    assert_eq!(child.vars.get_scalar("KEPT"), Some("value"));
    assert!(child.protected_root.is_some());
    assert_eq!(
        child.seen_secrets.iter().collect::<Vec<_>>(),
        vec![b"a-departed-secret".as_slice()]
    );
    assert!(
        Session::from_fork_image(parent.fork_image(false), ceiling)
            .protected_root
            .is_none()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_lowered_limit_survives_a_snapshot_and_a_fork_image() {
    let mut parent = Session::new(false).unwrap();
    parent.set_limits(nix::sys::resource::Resource::RLIMIT_NOFILE, (256, 512));
    let mut wire = Vec::new();
    parent.snapshot().write_to(&mut wire).unwrap();
    let restored =
        Session::restore(shell_core::SessionSnapshot::read_from(wire.as_slice()).unwrap());
    let forked = Session::from_fork_image(
        serde_json::from_slice(&serde_json::to_vec(&parent.fork_image(false)).unwrap()).unwrap(),
        Confinement::unbounded(),
    );
    for session in [restored, forked] {
        assert_eq!(
            session.limits(nix::sys::resource::Resource::RLIMIT_NOFILE),
            (256, 512)
        );
    }
}

#[test]
fn a_handoff_without_a_sandbox_policy_is_an_error() {
    let mut wire = Vec::new();
    Session::new(false)
        .unwrap()
        .snapshot()
        .write_to(&mut wire)
        .unwrap();
    let mut child = Session::new(false).unwrap();
    let snapshot = shell_core::SessionSnapshot::read_from(wire.as_slice()).unwrap();
    assert!(child.adopt_handoff(snapshot).is_err());
}

fn touch_through_external(
    session: &mut Session,
    target: &Path,
    koa_child: bool,
) -> Result<(), shell_core::SpawnError> {
    use std::process::Stdio;
    let argv = ["/usr/bin/touch".to_string(), target.display().to_string()];
    let spec = ExternalSpec {
        argv: &argv,
        env: &[],
        stdin: Stdio::null(),
        stdout: Stdio::null(),
        stderr: Stdio::null(),
        extra_fds: Vec::new(),
        group: ChildGroup::Shared,
        claim_terminal: false,
        ignore_interrupts: false,
        koa_child,
        exec_options: None,
    };
    let _ = spawn_external(session, spec)?.wait();
    Ok(())
}

#[test]
fn dry_run_refuses_every_external_where_it_would_be_spawned() {
    let root = scratch("dry-spawn");
    let mut session = Session::new(false).unwrap();
    for policy in [
        confined(&root, true),
        SandboxPolicy {
            dry_run: true,
            ..SandboxPolicy::default()
        },
    ] {
        confine(&mut session, &policy).unwrap();
        let refused = touch_through_external(&mut session, &root.join("made"), false);
        assert_eq!(
            refused.unwrap_err().diag.code,
            shell_core::value::Code::Policy
        );
        assert!(!root.join("made").exists());
    }
    confine(&mut session, &confined(&root, false)).unwrap();
    touch_through_external(&mut session, &root.join("made"), false).unwrap();
    assert!(root.join("made").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn dry_run_never_grants_the_writable_roots_to_the_koa_child_it_still_spawns() {
    let root = scratch("dry-root");
    let mut session = Session::new(false).unwrap();
    confine(&mut session, &confined(&root, true)).unwrap();
    touch_through_external(&mut session, &root.join("made"), true).unwrap();
    assert!(!root.join("made").exists());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn roots_are_opened_when_the_policy_is_installed_and_dropped_when_it_is_cleared() {
    let root = scratch("install");
    let (first, other) = (root.join("first"), root.join("other"));
    std::fs::create_dir_all(&first).unwrap();
    std::fs::create_dir_all(&other).unwrap();
    let mut session = Session::new(false).unwrap();
    session
        .admit_policy(Some(&confined(&first, false)), |_, _| None)
        .unwrap();
    std::fs::rename(&first, root.join("moved")).unwrap();
    symlink(&other, &first).unwrap();
    assert!(create(&mut session, &first.join("f")));
    assert!(root.join("moved/f").exists() && !other.join("f").exists());

    session.end_exec();
    std::fs::remove_file(&first).unwrap();
    std::fs::create_dir(&first).unwrap();
    session
        .admit_policy(Some(&confined(&first, false)), |_, _| None)
        .unwrap();
    assert!(create(&mut session, &first.join("g")));
    assert!(first.join("g").exists());

    session.end_exec();
    assert!(!session.sandbox().restricted());
    assert!(
        session
            .admit_policy(Some(&confined(&root.join("nope"), false)), |_, _| None)
            .is_err()
    );
    assert_eq!(*session.sandbox(), SandboxPolicy::deny_all());
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_narrowed_root_stays_under_the_ceilings_held_directory_after_its_path_is_swapped() {
    let root = scratch("narrow-swap").canonicalize().unwrap();
    let (r, d) = (root.join("r"), root.join("d"));
    std::fs::create_dir_all(r.join("sub")).unwrap();
    std::fs::create_dir_all(d.join("sub")).unwrap();
    let mut session = Session::new(false).unwrap();
    session.set_ceiling(Confinement::pin(&confined(&r, false), &root).unwrap());
    std::fs::rename(&r, root.join("r.old")).unwrap();
    symlink(&d, &r).unwrap();
    session
        .admit_policy(Some(&confined(&r.join("sub"), false)), |_, _| None)
        .unwrap();
    assert!(create(&mut session, &r.join("sub/f")));
    assert!(root.join("r.old/sub/f").exists());
    assert!(!d.join("sub/f").exists());
    assert!(!create(&mut session, &d.join("sub/g")));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn an_absolute_symlink_inside_the_ceiling_cannot_carry_a_root_out() {
    let root = scratch("abs-symlink-narrow").canonicalize().unwrap();
    let (r, d) = (root.join("r"), root.join("d"));
    std::fs::create_dir_all(&r).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    symlink(&d, r.join("a")).unwrap();
    let ceiling = Confinement::pin(&confined(&r, false), &root).unwrap();
    let err = ceiling
        .narrow(Some(&confined(&r.join("a"), false)), &root)
        .unwrap_err();
    assert!(
        err.message.contains("outside the session's policy"),
        "{}",
        err.message
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_refused_admission_leaves_deny_all_not_the_ceiling() {
    let root = scratch("refused-deny-all").canonicalize().unwrap();
    let (r, d) = (root.join("r"), root.join("d"));
    std::fs::create_dir_all(&r).unwrap();
    std::fs::create_dir_all(&d).unwrap();
    let mut session = Session::new(false).unwrap();
    session.set_ceiling(Confinement::pin(&confined(&r, false), &root).unwrap());

    assert!(matches!(
        session.admit_policy(Some(&confined(&d, false)), |_, _| None),
        Err(Refusal::Policy(_))
    ));
    assert_eq!(*session.sandbox(), SandboxPolicy::deny_all());
    assert!(!create(&mut session, &r.join("f")));

    session.end_exec();
    assert!(matches!(
        session.admit_policy(Some(&confined(&r, false)), |_, _| Some(
            "blocked".to_string()
        )),
        Err(Refusal::Precheck(_))
    ));
    assert_eq!(*session.sandbox(), SandboxPolicy::deny_all());
    assert!(!create(&mut session, &r.join("f")));
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn a_failed_install_in_a_handoff_child_is_deny_all() {
    let root = scratch("handoff-fail").canonicalize().unwrap();
    let mut parent = Session::new(false).unwrap();
    let gone = root.join("gone");
    std::fs::create_dir(&gone).unwrap();
    confine(&mut parent, &confined(&gone, false)).unwrap();
    std::fs::remove_dir(&gone).unwrap();

    let mut wire = Vec::new();
    parent.handoff().write_to(&mut wire).unwrap();
    let mut child = Session::new(false).unwrap();
    assert!(
        child
            .adopt_handoff(shell_core::SessionSnapshot::read_from(wire.as_slice()).unwrap())
            .is_err()
    );
    assert_eq!(*child.sandbox(), SandboxPolicy::deny_all());
    assert!(!create(&mut child, &root.join("f")));
    child.end_exec();
    assert_eq!(*child.sandbox(), SandboxPolicy::deny_all());

    let mut empty_wire = Vec::new();
    Session::new(false)
        .unwrap()
        .snapshot()
        .write_to(&mut empty_wire)
        .unwrap();
    let mut missing = Session::new(false).unwrap();
    assert!(
        missing
            .adopt_handoff(shell_core::SessionSnapshot::read_from(empty_wire.as_slice()).unwrap())
            .is_err()
    );
    assert_eq!(*missing.sandbox(), SandboxPolicy::deny_all());
    assert!(!create(&mut missing, &root.join("g")));
    std::fs::remove_dir_all(&root).unwrap();
}
