use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};

use shell_kernel::{SandboxPolicy, Session};

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("koa-sandbox-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let _ = std::fs::create_dir_all(&dir);
    dir
}

fn confined(root: &Path, dry_run: bool) -> SandboxPolicy {
    SandboxPolicy {
        allow_network: false,
        writable_paths: vec![root.to_path_buf()],
        dry_run,
    }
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
    symlink(&sub, inside.join("link_in")).unwrap();
    symlink(inside.join("loop_b"), inside.join("loop_a")).unwrap();
    symlink(inside.join("loop_a"), inside.join("loop_b")).unwrap();
    let policy = confined(&inside, false);

    assert!(
        policy
            .check_write(&inside.join("link_out/ghost/../pwned"))
            .is_err()
    );
    assert!(policy.check_write(&inside.join("dangling")).is_err());
    assert!(policy.check_write(&sub.join("rel_dangling")).is_err());
    assert!(
        policy
            .check_write(&inside.join("ghost/../dangling"))
            .is_err()
    );
    assert!(policy.check_write(&inside.join("../outside/x")).is_err());
    assert!(policy.check_write(&inside.join("loop_a")).is_err());

    assert!(
        policy
            .check_write(&inside.join("link_in/ghost/../ok.txt"))
            .is_ok()
    );
    assert!(policy.check_write(&sub.join("new.txt")).is_ok());
    assert!(
        confined(&inside, true)
            .check_write(&sub.join("new.txt"))
            .is_err()
    );
    std::fs::remove_dir_all(&root).unwrap();
}

#[test]
fn undo_checks_the_sandbox_and_refuses_over_external_edits_unless_forced() {
    let root = scratch("undo");
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    std::fs::write(&a, "v0\n").unwrap();
    std::fs::write(&b, "b0\n").unwrap();
    let mut session = Session::new(false).unwrap();
    session.cwd = root.clone();
    session.begin_tx("edit-both");
    assert!(session.record_preimage(&a));
    assert!(session.record_preimage(&b));
    std::fs::write(&a, "v1\n").unwrap();
    std::fs::write(&b, "b1\n").unwrap();
    session.finish_tx();

    session.mark_opaque("pytest".to_string());
    std::fs::write(&b, "external\n").unwrap();
    assert!(session.undo_last(false).is_err());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "external\n");

    session.sandbox = confined(&root, true);
    assert!(session.undo_last(true).is_err());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");

    session.sandbox = confined(&root, false);
    assert!(session.undo_last(true).is_ok());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v0\n");
    assert_eq!(std::fs::read_to_string(&b).unwrap(), "b0\n");

    session.sandbox = confined(&root, true);
    assert!(session.redo_last().is_err());
    session.sandbox = confined(&root, false);
    assert!(session.redo_last().is_ok());
    assert_eq!(std::fs::read_to_string(&a).unwrap(), "v1\n");
    std::fs::remove_dir_all(&root).unwrap();
}
