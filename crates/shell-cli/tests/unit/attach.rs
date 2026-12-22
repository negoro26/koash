#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use super::*;
use std::os::unix::fs::{MetadataExt, symlink};

#[test]
fn the_meta_log_is_private_and_never_written_through_a_link() {
    let dir = std::env::temp_dir().join(format!("koa-metalog-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let done = json!({"event": "completed", "id": 1, "exit_code": 0});

    let log = dir.join("log");
    log_completion(log.to_str().unwrap(), "echo hi", &done);
    assert_eq!(std::fs::metadata(&log).unwrap().mode() & 0o777, 0o600);
    assert!(std::fs::read_to_string(&log).unwrap().contains("echo hi"));

    let victim = dir.join("victim");
    std::fs::write(&victim, "precious\n").unwrap();
    let link = dir.join("link");
    symlink(&victim, &link).unwrap();
    log_completion(link.to_str().unwrap(), "echo leak", &done);
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious\n");
    std::fs::remove_dir_all(&dir).unwrap();
}
