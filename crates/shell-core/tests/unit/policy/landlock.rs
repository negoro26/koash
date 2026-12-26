use super::*;

#[test]
fn abi_max_caps_down_and_never_widens() {
    use std::ffi::OsStr;
    assert_eq!(cap_abi(Some(11), None), Some(11));
    assert_eq!(cap_abi(Some(11), Some(OsStr::new("5"))), Some(5));
    assert_eq!(cap_abi(Some(4), Some(OsStr::new("9"))), Some(4));
    assert_eq!(cap_abi(Some(11), Some(OsStr::new("0"))), None);
    assert_eq!(cap_abi(Some(11), Some(OsStr::new("-1"))), None);
    assert_eq!(cap_abi(Some(11), Some(OsStr::new("bad"))), Some(11));
    assert_eq!(cap_abi(None, Some(OsStr::new("6"))), None);
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "test fixture uses a private temp dir and forks directly to apply the ruleset in isolation"
)]
fn the_ruleset_ignores_roots_under_dry_run() {
    let Some(abi) = probe_landlock_abi().filter(|&v| v >= ABI_TRUNCATE) else {
        return;
    };
    let dir = std::env::temp_dir().join(format!("koa-dry-ruleset-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let dir = dir.canonicalize().unwrap();
    let roots = WriteRoots::open(std::slice::from_ref(&dir)).unwrap();
    let policy = SandboxPolicy {
        allow_network: true,
        write_access: vec![dir.clone()].into(),
        dry_run: true,
    };
    let ruleset = policy
        .ruleset_at(Some(abi), Some(&roots))
        .unwrap()
        .expect("dry_run builds a ruleset");
    let target = std::ffi::CString::new(dir.join("made").to_str().unwrap()).unwrap();
    let fd = ruleset.as_raw_fd();
    // SAFETY: the test harness has other threads, so the child is limited to async-signal-safe calls
    // and `_exit`s without returning into Rust; the arm below does so.
    let pid = unsafe { libc::fork() };
    match pid {
        // SAFETY: only prctl, syscall, open, close and _exit run, without allocating; `target` and
        // `fd` were made before the fork and `ruleset` is still alive.
        0 => unsafe {
            libc::prctl(libc::PR_SET_NO_NEW_PRIVS, 1, 0, 0, 0);
            if libc::syscall(libc::SYS_landlock_restrict_self, fd, 0u32) != 0 {
                libc::_exit(250);
            }
            let out = libc::open(target.as_ptr(), libc::O_WRONLY | libc::O_CREAT, 0o644);
            if out >= 0 {
                libc::close(out);
                libc::_exit(0);
            }
            libc::_exit(
                std::io::Error::last_os_error()
                    .raw_os_error()
                    .unwrap_or(251),
            );
        },
        p if p > 0 => {
            let mut status = 0;
            // SAFETY: `status` is a live, writable int, and `p` is the child forked above.
            unsafe { libc::waitpid(p, &mut status, 0) };
            let existed = dir.join("made").exists();
            let _ = std::fs::remove_dir_all(&dir);
            assert!(libc::WIFEXITED(status));
            assert_eq!(libc::WEXITSTATUS(status), libc::EACCES);
            assert!(!existed);
        }
        _ => {
            let _ = std::fs::remove_dir_all(&dir);
            panic!("fork failed");
        }
    }
}
