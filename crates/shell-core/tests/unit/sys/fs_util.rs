#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use super::*;
use std::os::unix::fs::symlink;
use std::path::PathBuf;

fn scratch(tag: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("koa-fsutil-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn mode(path: &Path) -> u32 {
    std::fs::symlink_metadata(path).unwrap().mode() & 0o7777
}

#[test]
fn a_private_file_replaces_a_planted_link_instead_of_writing_through_it() {
    let dir = scratch("link");
    let victim = dir.join("victim");
    std::fs::write(&victim, "precious").unwrap();
    let path = dir.join("snap");
    symlink(&victim, &path).unwrap();
    let parent = DirFd::open(&dir).unwrap();
    parent
        .create_private_file("snap")
        .unwrap()
        .write_all(b"x")
        .unwrap();
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "x");
    assert_eq!(mode(&path), 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_sweep_unlinks_through_the_held_directory_even_after_its_path_is_swapped() {
    let dir = scratch("sweep");
    let held = dir.join("spills");
    let elsewhere = dir.join("elsewhere");
    for d in [&held, &elsewhere] {
        std::fs::create_dir(d).unwrap();
        std::fs::write(d.join("stale"), "x").unwrap();
        std::fs::write(d.join("fresh"), "x").unwrap();
        let stale = File::options().write(true).open(d.join("stale")).unwrap();
        stale
            .set_modified(SystemTime::now() - Duration::from_secs(7200))
            .unwrap();
    }
    symlink(elsewhere.join("stale"), held.join("link")).unwrap();
    std::fs::create_dir(held.join("sub")).unwrap();
    let handle = DirFd::open(&held).unwrap();
    std::fs::rename(&held, dir.join("moved")).unwrap();
    symlink(&elsewhere, &held).unwrap();

    let removed = handle.remove_stale_files(Duration::from_secs(3600));

    assert_eq!(removed, 1);
    assert!(
        elsewhere.join("stale").exists(),
        "a file outside was unlinked"
    );
    assert!(!dir.join("moved/stale").exists());
    assert!(dir.join("moved/fresh").exists());
    assert!(dir.join("moved/sub").is_dir());
    assert!(std::fs::symlink_metadata(dir.join("moved/link")).is_ok());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_private_dir_is_created_0700_tightened_when_loose_and_refused_when_a_link() {
    let dir = scratch("dir");
    let made = dir.join("made");
    private_dir(&made).unwrap();
    assert_eq!(mode(&made), 0o700);

    let loose = dir.join("loose");
    std::fs::create_dir(&loose).unwrap();
    std::fs::set_permissions(&loose, std::fs::Permissions::from_mode(0o755)).unwrap();
    private_dir(&loose).unwrap();
    assert_eq!(mode(&loose), 0o700);

    let link = dir.join("link");
    symlink(&made, &link).unwrap();
    assert!(private_dir(&link).is_err());
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_private_append_never_follows_a_link_and_tightens_an_old_file() {
    let dir = scratch("append");
    let victim = dir.join("victim");
    std::fs::write(&victim, "precious").unwrap();
    let link = dir.join("history");
    symlink(&victim, &link).unwrap();
    assert!(open_private_append(&link).is_err());
    assert!(open_private_read(&link).is_err());
    assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious");

    let old = dir.join("old");
    std::fs::write(&old, "").unwrap();
    std::fs::set_permissions(&old, std::fs::Permissions::from_mode(0o644)).unwrap();
    open_private_append(&old).unwrap().write_all(b"x").unwrap();
    assert_eq!(mode(&old), 0o600);
    let fresh = dir.join("fresh");
    open_private_append(&fresh).unwrap();
    assert_eq!(mode(&fresh), 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_restored_file_ends_with_exactly_its_original_bits_and_never_a_wider_umask_default() {
    let dir = scratch("restore");
    let src = dir.join("src");
    std::fs::write(&src, "data").unwrap();
    let dst = dir.join("dst");
    let flags = OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC;
    let mut to = crate::policy::confine::Gate::Open
        .at(&dst)
        .unwrap()
        .open(flags, 0o600)
        .unwrap();
    restore_file(File::open(&src).unwrap(), &mut to).unwrap();
    assert_eq!(std::fs::read_to_string(&dst).unwrap(), "data");
    assert_eq!(mode(&dst), 0o600);
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_planted_fifo_is_refused_instead_of_hanging_the_open() {
    let dir = scratch("fifo");
    let fifo = dir.join("history");
    nix::unistd::mkfifo(&fifo, Mode::from_bits_truncate(0o600)).unwrap();
    let opens: [fn(&Path) -> io::Result<File>; 3] =
        [open_private_read, open_private_append, open_unfollowed];
    for open in opens {
        let (done, result) = std::sync::mpsc::channel();
        let path = fifo.clone();
        std::thread::spawn(move || done.send(open(&path).is_err()).unwrap_or(()));
        assert_eq!(result.recv_timeout(Duration::from_secs(5)), Ok(true));
    }
    std::fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_sweep_never_takes_a_directory_whose_owner_is_acquiring_its_lease() {
    let dir = scratch("lease-race");
    let base = DirFd::open(&dir).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|scope| {
        for _ in 0..4 {
            scope.spawn(|| {
                while !done.load(Ordering::Relaxed) {
                    base.sweep_unleased();
                }
            });
        }
        let kept: Vec<bool> = (0..2000)
            .map(|round| {
                let name = format!("w{round}");
                let owned = base.child(&name, true).unwrap();
                let lease = Lease::acquire(&owned);
                let kept = lease.is_ok() && dir.join(&name).is_dir();
                drop(lease);
                let _ = std::fs::remove_dir_all(dir.join(&name));
                kept
            })
            .collect();
        done.store(true, Ordering::Relaxed);
        let lost = kept.iter().filter(|kept| !**kept).count();
        assert_eq!(lost, 0, "a sweep took {lost} directories from their owner");
    });
    std::fs::remove_dir_all(&dir).unwrap();
}
