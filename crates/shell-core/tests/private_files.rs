#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::error::Error;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use shell_core::History;

type Test = Result<(), Box<dyn Error>>;

fn scratch(tag: &str) -> Result<PathBuf, Box<dyn Error>> {
    let dir = std::env::temp_dir().join(format!("koa-private-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir)?;
    Ok(dir)
}

fn mode(path: &Path) -> Result<u32, Box<dyn Error>> {
    Ok(std::fs::symlink_metadata(path)?.mode() & 0o7777)
}

#[test]
fn history_is_written_private_and_never_through_a_link() -> Test {
    let dir = scratch("history")?;
    let path = dir.join("history");
    let mut history = History::at(path.clone());
    history.append("echo hi", "/", 0);
    assert_eq!(mode(&path)?, 0o600);
    assert_eq!(History::at(path).len(), 1);

    let victim = dir.join("victim");
    std::fs::write(&victim, "precious\n")?;
    let link = dir.join("linked");
    symlink(&victim, &link)?;
    let mut linked = History::at(link);
    linked.append("echo leak", "/", 0);
    assert_eq!(std::fs::read_to_string(&victim)?, "precious\n");
    std::fs::remove_dir_all(&dir)?;
    Ok(())
}
