#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::error::Error;
use std::os::unix::fs::{MetadataExt, symlink};
use std::path::{Path, PathBuf};

use shell_kernel::{History, Session};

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

fn session_in(root: &Path) -> Result<Session, Box<dyn Error>> {
    std::env::set_current_dir(root)?;
    let mut session = Session::new(false).map_err(|e| e.to_string())?;
    session.begin_tx("edit");
    Ok(session)
}

fn the_undo_store_is_private_and_ignores_planted_links() -> Test {
    let root = scratch("undo")?;
    let victim = root.join("victim");
    std::fs::write(&victim, "precious")?;
    let (a, b) = (root.join("a.txt"), root.join("b.txt"));
    std::fs::write(&a, "a")?;
    std::fs::write(&b, "b")?;
    std::fs::create_dir(root.join(".koa"))?;
    symlink(root.join("ghost"), root.join(".koa/.gitignore"))?;

    let mut session = session_in(&root)?;
    assert!(session.record_preimage(&a));
    assert!(
        !root.join("ghost").exists(),
        "dangling .gitignore link was followed"
    );
    assert_eq!(mode(&root.join(".koa"))?, 0o700);

    let store = std::fs::read_dir(root.join(".koa/undo"))?
        .next()
        .ok_or("no session dir")??
        .path();
    symlink(&victim, store.join("snap-2"))?;
    assert!(session.record_preimage(&b));
    assert_eq!(std::fs::read_to_string(&victim)?, "precious");
    assert_eq!(mode(&store.join("snap-2"))?, 0o600);
    drop(session);
    std::fs::remove_dir_all(&root)?;
    Ok(())
}

fn an_undo_directory_that_is_a_link_is_refused() -> Test {
    let root = scratch("undo-link")?;
    let elsewhere = scratch("undo-elsewhere")?;
    let a = root.join("a.txt");
    std::fs::write(&a, "a")?;
    std::fs::create_dir(root.join(".koa"))?;
    symlink(&elsewhere, root.join(".koa/undo"))?;

    let mut session = session_in(&root)?;
    assert!(!session.record_preimage(&a));
    assert_eq!(std::fs::read_dir(&elsewhere)?.count(), 0);
    drop(session);
    std::fs::remove_dir_all(&root)?;
    std::fs::remove_dir_all(&elsewhere)?;
    Ok(())
}

fn a_store_directory_swapped_for_a_link_after_the_first_snapshot_is_refused() -> Test {
    let root = scratch("undo-swap")?;
    let elsewhere = scratch("undo-swap-elsewhere")?;
    let files: Vec<PathBuf> = ["a", "b", "c"].iter().map(|n| root.join(n)).collect();
    for file in &files {
        std::fs::write(file, "x")?;
    }
    let mut session = session_in(&root)?;
    assert!(session.record_preimage(&files[0]));

    let undo = root.join(".koa/undo");
    let store = std::fs::read_dir(&undo)?
        .next()
        .ok_or("no session dir")??
        .path();
    let name = store.file_name().ok_or("store name")?.to_owned();
    std::fs::rename(&store, root.join("moved"))?;
    symlink(&elsewhere, &store)?;
    assert!(!session.record_preimage(&files[1]));
    assert_eq!(std::fs::read_dir(&elsewhere)?.count(), 0);
    std::fs::remove_file(&store)?;
    std::fs::rename(root.join("moved"), &store)?;

    std::fs::create_dir_all(elsewhere.join("undo"))?;
    std::fs::rename(&store, elsewhere.join("undo").join(&name))?;
    std::fs::rename(root.join(".koa"), root.join("koa-old"))?;
    symlink(&elsewhere, root.join(".koa"))?;
    assert!(!session.record_preimage(&files[2]));
    assert_eq!(
        std::fs::read_dir(elsewhere.join("undo").join(&name))?.count(),
        2
    );
    drop(session);
    std::fs::remove_dir_all(&root)?;
    std::fs::remove_dir_all(&elsewhere)?;
    Ok(())
}

#[test]
fn the_undo_store_resists_planted_entries() -> Test {
    the_undo_store_is_private_and_ignores_planted_links()?;
    an_undo_directory_that_is_a_link_is_refused()?;
    a_store_directory_swapped_for_a_link_after_the_first_snapshot_is_refused()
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
