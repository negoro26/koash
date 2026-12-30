#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and stand in for other programs"
)]
use std::error::Error;
use std::fs;
use std::os::unix::fs::{FileTypeExt, MetadataExt, PermissionsExt, symlink};
use std::path::PathBuf;
use std::process::Command;
use std::sync::mpsc::channel;

use shell_builtins::BUILTINS;
use shell_core::exec::{Base, run_program};
use shell_core::{Chunk, Session};

type Test = Result<(), Box<dyn Error>>;

/// One session in its own directory. Changes made through `std::fs` are those of another program.
struct Shell {
    session: Session,
    dir: PathBuf,
    /// The diagnostics of the last script.
    said: String,
}

impl Shell {
    fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("koa-undo-{}-{name}", std::process::id()));
        fs::create_dir(&dir)?;
        let mut session = Session::new(false)?;
        session.cwd = dir.clone().into();
        Ok(Self {
            session,
            dir,
            said: String::new(),
        })
    }

    fn run(&mut self, script: &str) -> Result<bool, Box<dyn Error>> {
        let (tx, rx) = channel::<Chunk>();
        let program = shell_syntax::parse(script)?;
        let ok = run_program(&mut self.session, &program, &Base::capture(tx), &BUILTINS).is_ok();
        self.said = rx
            .try_iter()
            .filter_map(|chunk| match chunk {
                Chunk::Diag(diag) => Some(diag.to_string()),
                _ => None,
            })
            .collect();
        Ok(ok)
    }

    fn path(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    fn read(&self, name: &str) -> Option<String> {
        fs::read_to_string(self.path(name)).ok()
    }

    fn mode(&self, name: &str, mode: u32) -> std::io::Result<()> {
        fs::set_permissions(self.path(name), fs::Permissions::from_mode(mode))
    }
}

impl Drop for Shell {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.dir);
    }
}

#[test]
fn undo_refuses_when_it_cannot_keep_what_it_would_replace() -> Test {
    let mut sh = Shell::new("over-budget")?;
    sh.run("echo header > log")?;
    fs::OpenOptions::new()
        .write(true)
        .open(sh.path("log"))?
        .set_len(70 << 20)?;
    let undone = sh.run("undo")?;
    let kept = fs::metadata(sh.path("log")).map(|m| m.len()).ok();
    // A filesystem that clones keeps the copy, so the undo may go through and redo returns it.
    if undone {
        assert!(sh.run("redo")?);
        assert_eq!(fs::metadata(sh.path("log"))?.len(), 70 << 20);
    } else {
        assert_eq!(kept, Some(70 << 20), "a refused undo changes nothing");
        assert!(!sh.run("undo -f")?, "a loss is never reported as success");
        assert_eq!(
            fs::metadata(sh.path("log"))?.len(),
            70 << 20,
            "the only copy stays"
        );
    }
    Ok(())
}

#[test]
fn redo_after_a_half_failed_undo_brings_the_result_back() -> Test {
    let mut sh = Shell::new("half")?;
    fs::create_dir(sh.path("p"))?;
    fs::write(sh.path("p/x"), "precious\n")?;
    sh.run("mv p/x y")?;
    sh.mode("p", 0o555)?;
    assert!(!sh.run("undo")?);
    sh.mode("p", 0o755)?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("p/x").as_deref(), Some("precious\n"));
    assert!(sh.run("redo")?);
    assert_eq!(sh.read("y").as_deref(), Some("precious\n"));
    Ok(())
}

#[test]
fn a_tree_with_a_link_is_saved_whole() -> Test {
    let mut sh = Shell::new("tree-link")?;
    fs::create_dir(sh.path("p"))?;
    fs::write(sh.path("p/one"), "1\n")?;
    fs::write(sh.path("p/two"), "2\n")?;
    symlink("one", sh.path("p/l"))?;
    assert!(sh.run("rm -r p")?);
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("p/one").as_deref(), Some("1\n"));
    assert_eq!(sh.read("p/two").as_deref(), Some("2\n"));
    assert_eq!(fs::read_link(sh.path("p/l"))?, PathBuf::from("one"));
    Ok(())
}

#[test]
fn undo_names_what_was_never_saved_and_restores_the_rest() -> Test {
    let mut sh = Shell::new("tree-special")?;
    fs::create_dir(sh.path("p"))?;
    fs::write(sh.path("p/one"), "1\n")?;
    fs::write(sh.path("p/two"), "2\n")?;
    let _socket = std::os::unix::net::UnixListener::bind(sh.path("p/sock"))?;
    assert!(sh.run("rm -r p")?);
    assert!(!sh.run("undo")?, "the socket cannot come back");
    assert_eq!(sh.read("p/one").as_deref(), Some("1\n"));
    assert_eq!(sh.read("p/two").as_deref(), Some("2\n"));
    Ok(())
}

#[test]
fn restoring_never_writes_through_a_link() -> Test {
    let mut sh = Shell::new("through")?;
    fs::write(sh.path("g"), "keep\n")?;
    fs::write(sh.path("t"), "target\n")?;
    symlink("t", sh.path("l"))?;
    sh.run("mv l g")?;
    sh.run("undo -f")?;
    assert_eq!(sh.read("t").as_deref(), Some("target\n"));

    sh.run("echo old > f; echo new > f")?;
    fs::remove_file(sh.path("f"))?;
    symlink("t", sh.path("f"))?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("t").as_deref(), Some("target\n"));
    assert!(fs::symlink_metadata(sh.path("f"))?.is_file());
    assert_eq!(sh.read("f").as_deref(), Some("old\n"));
    Ok(())
}

#[test]
fn a_write_through_a_link_is_undone_in_the_target() -> Test {
    let mut sh = Shell::new("write-link")?;
    fs::write(sh.path("t"), "target\n")?;
    symlink("t", sh.path("l"))?;
    sh.run("echo changed > l")?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("t").as_deref(), Some("target\n"));
    assert_eq!(fs::read_link(sh.path("l"))?, PathBuf::from("t"));
    Ok(())
}

#[test]
fn redo_keeps_an_edit_made_after_the_undo() -> Test {
    let mut sh = Shell::new("redo-edit")?;
    sh.run("echo v1 > f; echo v2 > f")?;
    sh.run("undo")?;
    fs::write(sh.path("f"), "my edit\n")?;
    assert!(!sh.run("redo")?);
    assert_eq!(sh.read("f").as_deref(), Some("my edit\n"));
    assert!(sh.run("redo -f")?);
    assert_eq!(sh.read("f").as_deref(), Some("v2\n"));
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("f").as_deref(), Some("my edit\n"));
    Ok(())
}

#[test]
fn undo_does_not_open_a_fifo() -> Test {
    let mut sh = Shell::new("fifo")?;
    sh.run("echo old > f; echo new > f")?;
    fs::remove_file(sh.path("f"))?;
    nix::unistd::mkfifo(
        &sh.path("f"),
        nix::sys::stat::Mode::from_bits_truncate(0o600),
    )?;
    assert!(!sh.run("undo")?);
    assert!(!sh.run("undo -f")?);
    let kind = fs::symlink_metadata(sh.path("f"))?.file_type();
    assert!(kind.is_fifo(), "what cannot be saved stays");
    Ok(())
}

#[test]
fn rollback_over_a_moved_tree_that_was_removed_leaves_no_trace_of_the_move() -> Test {
    let mut sh = Shell::new("rollback-tree")?;
    fs::create_dir(sh.path("d"))?;
    fs::write(sh.path("d/x"), "x\n")?;
    sh.run("mv d e")?;
    sh.run("rm -r e")?;
    assert!(sh.run("rollback tx_001")?);
    assert_eq!(sh.read("d/x").as_deref(), Some("x\n"));
    assert!(!sh.path("e").exists());
    assert!(sh.run("redo")?);
    assert!(!sh.path("d").exists() && !sh.path("e").exists());
    Ok(())
}

#[test]
fn two_names_for_one_file_get_the_oldest_content() -> Test {
    let mut sh = Shell::new("alias")?;
    fs::create_dir(sh.path("a"))?;
    fs::write(sh.path("a/f"), "v1\n")?;
    symlink("a", sh.path("z"))?;
    sh.run("{ echo v2 > a/f; echo v3 > z/f; }")?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("a/f").as_deref(), Some("v1\n"));
    assert!(sh.run("redo")?);
    assert_eq!(sh.read("a/f").as_deref(), Some("v3\n"));

    // The second name is saved after the first write, holding what the command itself wrote.
    sh.run("{ echo v4 > a/new; echo v5 > z/new; }")?;
    assert!(sh.run("undo")?);
    assert!(!sh.path("a/new").exists(), "{}", sh.said);

    fs::write(sh.path("x"), "v1\n")?;
    fs::hard_link(sh.path("x"), sh.path("y"))?;
    sh.run("{ echo v2 > x; echo v3 > y; }")?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("x").as_deref(), Some("v1\n"));
    assert_eq!(fs::metadata(sh.path("x"))?.nlink(), 2);
    Ok(())
}

#[test]
fn a_retry_after_a_change_of_type_keeps_the_first_copy() -> Test {
    let mut sh = Shell::new("retry-type")?;
    fs::create_dir(sh.path("a"))?;
    fs::create_dir(sh.path("d"))?;
    sh.run("{ echo 1 > a/n; rm -r d; echo ZZZ > d; }")?;
    sh.mode("a", 0o555)?;
    assert!(!sh.run("undo")?);
    sh.mode("a", 0o755)?;
    assert!(sh.run("undo")?, "{}", sh.said);
    assert!(sh.path("d").is_dir());
    assert!(sh.run("redo")?, "{}", sh.said);
    assert_eq!(sh.read("d").as_deref(), Some("ZZZ\n"));
    Ok(())
}

#[test]
fn undo_of_mv_leaves_the_other_names_of_the_file_it_moved_alone() -> Test {
    let mut sh = Shell::new("mv-hard")?;
    fs::write(sh.path("a"), "AAA\n")?;
    fs::write(sh.path("b"), "BBB\n")?;
    fs::hard_link(sh.path("b"), sh.path("k"))?;
    sh.run("mv b a")?;
    assert!(sh.run("undo")?);
    assert_eq!(sh.read("a").as_deref(), Some("AAA\n"));
    assert_eq!(sh.read("b").as_deref(), Some("BBB\n"));
    assert_eq!(sh.read("k").as_deref(), Some("BBB\n"));
    Ok(())
}

#[test]
fn force_never_removes_the_only_copy() -> Test {
    let mut sh = Shell::new("mv-big")?;
    fs::create_dir(sh.path("d"))?;
    fs::write(sh.path("d/small"), "s\n")?;
    fs::File::create(sh.path("d/big"))?.set_len(70 << 20)?;
    sh.run("mv d e")?;
    let undone = sh.run("undo -f")?;
    let size = |name| fs::metadata(sh.path(name)).map(|m| m.len()).ok();
    assert!(
        size("d/big") == Some(70 << 20) || (!undone && size("e/big") == Some(70 << 20)),
        "{}",
        sh.said
    );
    assert_eq!(sh.read("d/small").as_deref(), Some("s\n"));
    Ok(())
}

#[test]
fn a_restored_file_keeps_its_attributes() -> Test {
    let mut sh = Shell::new("xattr")?;
    sh.run("echo v1 > f")?;
    let set = Command::new("setfattr")
        .args(["-n", "user.k", "-v", "kept"])
        .arg(sh.path("f"))
        .status()?;
    assert!(set.success());
    sh.run("echo v2 > f")?;
    assert!(sh.run("undo")?);
    let got = Command::new("getfattr")
        .args(["--only-values", "-n", "user.k"])
        .arg(sh.path("f"))
        .output()?;
    assert_eq!(got.stdout, b"kept");
    Ok(())
}

#[test]
fn a_file_replaces_a_directory_that_another_program_filled() -> Test {
    let mut sh = Shell::new("filled")?;
    fs::write(sh.path("f"), "A\n")?;
    sh.run("{ rm f; mkdir f; }")?;
    fs::write(sh.path("f/user"), "u\n")?;
    assert!(sh.run("undo -f")?, "{}", sh.said);
    assert_eq!(sh.read("f").as_deref(), Some("A\n"));
    assert!(sh.run("redo")?, "{}", sh.said);
    assert_eq!(sh.read("f/user").as_deref(), Some("u\n"));
    Ok(())
}

#[test]
fn a_rollback_that_stops_still_says_what_it_gave_up() -> Test {
    let mut sh = Shell::new("rollback-said")?;
    fs::create_dir(sh.path("p"))?;
    let _socket = std::os::unix::net::UnixListener::bind(sh.path("sock"))?;
    sh.run("echo a > p/new")?;
    sh.run("rm sock")?;
    sh.mode("p", 0o555)?;
    let done = sh.run("rollback tx_001")?;
    sh.mode("p", 0o755)?;
    assert!(!done);
    assert!(sh.said.contains("sock"), "{}", sh.said);
    Ok(())
}

#[test]
fn redo_is_not_stopped_by_an_edit_to_a_file_the_undo_never_touched() -> Test {
    let mut sh = Shell::new("untouched")?;
    fs::write(sh.path("g"), "g\n")?;
    sh.run("{ echo new > f; rm nothing g/x; echo g > g; }")?;
    assert!(sh.run("undo")?);
    fs::write(sh.path("g"), "edited\n")?;
    assert!(sh.run("redo")?, "{}", sh.said);
    assert_eq!(sh.read("g").as_deref(), Some("edited\n"));
    Ok(())
}

#[test]
fn redo_does_not_remove_a_copy_made_after_the_undo() -> Test {
    let mut sh = Shell::new("copied-in")?;
    sh.run("mkdir p; echo same > p/old; rm -r p")?;
    assert!(sh.run("undo")?);
    fs::copy(sh.path("p/old"), sh.path("p/new"))?;
    assert!(!sh.run("redo")?);
    assert_eq!(sh.read("p/new").as_deref(), Some("same\n"));
    assert_eq!(sh.read("p/old").as_deref(), Some("same\n"));
    Ok(())
}

#[test]
fn redo_refuses_content_that_another_file_of_the_command_held() -> Test {
    let mut sh = Shell::new("swapped-in")?;
    sh.run("echo A > a; echo B > b; { echo A2 > a; echo B2 > b; }")?;
    assert!(sh.run("undo")?);
    fs::write(sh.path("a"), "B\n")?;
    assert!(!sh.run("redo")?);
    assert_eq!(sh.read("a").as_deref(), Some("B\n"));
    assert_eq!(sh.read("b").as_deref(), Some("B\n"));
    Ok(())
}

#[test]
fn force_names_the_directory_it_has_to_leave() -> Test {
    let mut sh = Shell::new("stays")?;
    sh.run("echo old > d; { rm d; mkdir d; }")?;
    fs::File::create(sh.path("d/big"))?.set_len(70 << 20)?;
    let undone = sh.run("undo -f")?;
    // A filesystem that clones keeps the big file, and then all goes back.
    if undone {
        assert_eq!(sh.read("d").as_deref(), Some("old\n"));
    } else {
        assert!(sh.path("d/big").exists());
        assert!(sh.said.contains("d (holds what stays)"), "{}", sh.said);
    }
    Ok(())
}

#[test]
fn a_path_that_came_to_mean_another_file_is_saved_again() -> Test {
    let mut sh = Shell::new("relinked")?;
    sh.run("mkdir t l; echo keep > t/k; echo own > l/k")?;
    symlink("t", sh.path("lnk"))?;
    sh.run("{ rm -r l; mv lnk l; echo z > l/k; }")?;
    assert!(sh.run("undo")?, "{}", sh.said);
    assert_eq!(sh.read("t/k").as_deref(), Some("keep\n"));
    assert_eq!(sh.read("l/k").as_deref(), Some("own\n"));
    assert_eq!(fs::read_link(sh.path("lnk"))?, PathBuf::from("t"));
    assert!(fs::symlink_metadata(sh.path("l"))?.is_dir());
    assert!(sh.run("redo")?, "{}", sh.said);
    assert_eq!(sh.read("t/k").as_deref(), Some("z\n"));
    assert_eq!(fs::read_link(sh.path("l"))?, PathBuf::from("t"));
    Ok(())
}

#[test]
fn a_failure_in_the_middle_leaves_everything_as_it_was() -> Test {
    let mut sh = Shell::new("atomic")?;
    sh.run("mkdir ro; echo y > ro/y; echo old > a; { rm ro/y; echo new > a; }")?;
    sh.mode("ro", 0o555)?;
    assert!(!sh.run("undo")?);
    assert_eq!(sh.read("a").as_deref(), Some("new\n"), "{}", sh.said);
    sh.mode("ro", 0o755)?;
    assert!(sh.run("undo")?);

    sh.run("{ echo v2 > a; echo x > ro/new; }")?;
    assert!(sh.run("undo")?);
    sh.mode("ro", 0o555)?;
    assert!(!sh.run("redo")?);
    assert_eq!(sh.read("a").as_deref(), Some("old\n"), "{}", sh.said);
    sh.mode("ro", 0o755)?;
    assert!(sh.run("redo")?);
    assert_eq!(sh.read("a").as_deref(), Some("v2\n"));
    assert_eq!(sh.read("ro/new").as_deref(), Some("x\n"));
    Ok(())
}

#[test]
fn a_write_through_a_link_that_the_entry_then_replaces_is_undone() -> Test {
    let mut sh = Shell::new("unlinked-after")?;
    sh.run("mkdir t; echo own > t/k")?;
    symlink("t", sh.path("l"))?;
    sh.run("{ echo z > l/k; rm l; mkdir l; echo q > l/k; }")?;
    assert!(sh.run("undo")?, "{}", sh.said);
    assert_eq!(sh.read("t/k").as_deref(), Some("own\n"));
    assert_eq!(fs::read_link(sh.path("l"))?, PathBuf::from("t"));
    Ok(())
}
