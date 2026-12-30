#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures use a private temp dir and re-exec the test binary directly to run single-threaded"
)]
use std::error::Error;
use std::path::PathBuf;
use std::process::Command;

use nix::fcntl::OFlag;
use shell_core::{Confinement, Gate, SandboxPolicy, Session, probe_landlock_abi};

const ENV_DIR: &str = "KOA_SELF_CONFINE_DIR";

type Res = Result<(), Box<dyn Error>>;

fn write_attempt(path: &std::path::Path) -> Result<(), Option<i32>> {
    Gate::Open
        .at(path)
        .map_err(|_| None)?
        .open(OFlag::O_WRONLY | OFlag::O_CREAT, 0o644)
        .map(drop)
        .map_err(|e| e.raw_os_error())
}

fn child_confine(root: PathBuf) -> Res {
    let inside = root.join("inside").canonicalize()?;
    let outside = root.join("outside").canonicalize()?;
    let mut session = Session::new(false)?;
    let policy = SandboxPolicy {
        allow_network: true,
        write_access: vec![inside.clone()].into(),
        dry_run: false,
    };
    let ceiling = Confinement::pin(&policy, &root)?;
    session.set_ceiling(ceiling);
    let _signal_scope = session.confine_process()?;

    assert_eq!(
        write_attempt(&outside.join("blocked-main")),
        Err(Some(nix::libc::EACCES))
    );
    assert!(write_attempt(&inside.join("ok-main")).is_ok());

    let inside_thread = inside.clone();
    let outside_thread = outside.clone();
    std::thread::spawn(move || {
        assert_eq!(
            write_attempt(&outside_thread.join("blocked-thread")),
            Err(Some(nix::libc::EACCES))
        );
        assert!(write_attempt(&inside_thread.join("ok-thread")).is_ok());
    })
    .join()
    .map_err(|_| "thread panicked")?;
    Ok(())
}

fn test_enforces_and_inherits() -> Res {
    let root = std::env::temp_dir().join(format!("koa-self-confine-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(root.join("inside"))?;
    std::fs::create_dir_all(root.join("outside"))?;

    let status = Command::new(std::env::current_exe()?)
        .env(ENV_DIR, &root)
        .status()?;

    let inside_ok = root.join("inside/ok-main").exists() && root.join("inside/ok-thread").exists();
    let outside_clean = !root.join("outside/blocked-main").exists()
        && !root.join("outside/blocked-thread").exists();
    let _ = std::fs::remove_dir_all(&root);
    assert!(status.success(), "child exited with {status}");
    assert!(inside_ok, "writes inside the root did not succeed");
    assert!(outside_clean, "writes outside the root were not blocked");
    Ok(())
}

fn test_refuses_multithreaded() -> Res {
    let root = std::env::temp_dir().join(format!("koa-self-confine-mt-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root)?;
    let root_canon = root.canonicalize()?;
    let (tx, rx) = std::sync::mpsc::channel::<()>();
    let (ready_tx, ready_rx) = std::sync::mpsc::channel::<()>();
    let handle = std::thread::spawn(move || {
        let _ = ready_tx.send(());
        let _ = rx.recv();
    });
    ready_rx.recv()?;
    let mut session = Session::new(false)?;
    let policy = SandboxPolicy {
        allow_network: true,
        write_access: vec![root_canon].into(),
        dry_run: false,
    };
    let ceiling = Confinement::pin(&policy, &root)?;
    session.set_ceiling(ceiling);
    let err = match session.confine_process() {
        Err(err) => err,
        Ok(_) => return Err("expected confine_process to refuse multi-threaded process".into()),
    };
    let _ = tx.send(());
    handle.join().map_err(|_| "thread panicked")?;
    let _ = std::fs::remove_dir_all(&root);
    assert!(
        err.message.contains("multi-threaded"),
        "unexpected error: {}",
        err.message
    );
    Ok(())
}

fn main() -> Res {
    if let Ok(raw) = std::env::var(ENV_DIR) {
        return child_confine(PathBuf::from(raw));
    }
    if !probe_landlock_abi().is_some_and(|abi| abi >= 3) {
        eprintln!("skipped: Landlock ABI < 3");
        return Ok(());
    }
    test_enforces_and_inherits()?;
    test_refuses_multithreaded()?;
    Ok(())
}
