#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::os::unix::fs::symlink;
use std::path::Path;

use super::*;

fn session() -> Session {
    Session::new(false).unwrap()
}

#[test]
fn the_filesystem_root_and_symlinks_to_it_are_protected() {
    let dir = std::env::temp_dir().join(format!("koa-rm-root-{}", std::process::id()));
    fs::create_dir_all(&dir).unwrap();
    symlink("/", dir.join("rootlink")).unwrap();
    let s = session();
    assert!(protected_root(&s, Path::new("/")).is_some());
    assert!(protected_root(&s, Path::new("/.")).is_some());
    assert!(protected_root(&s, Path::new("/usr/..")).is_some());
    assert!(protected_root(&s, &dir.join("rootlink/")).is_some());
    assert!(protected_root(&s, &dir).is_none());
    assert!(protected_root(&s, Path::new("/nonexistent-koa-path")).is_none());
    fs::remove_dir_all(&dir).unwrap();
}
