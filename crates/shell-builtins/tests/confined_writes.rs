#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::error::Error;
use std::os::unix::fs::symlink;
use std::path::{Path, PathBuf};
use std::sync::mpsc::channel;

use shell_builtins::BUILTINS;
use shell_core::exec::{Base, run_program};
use shell_core::{Confinement, SandboxPolicy, Session};

type Test = Result<(), Box<dyn Error>>;

struct World {
    root: PathBuf,
}

impl World {
    fn new(label: &str) -> Result<Self, Box<dyn Error>> {
        let root =
            std::env::temp_dir().join(format!("koa-confined-{}-{label}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        std::fs::create_dir_all(root.join("box"))?;
        std::fs::create_dir_all(root.join("outside"))?;
        std::fs::write(root.join("outside/target"), "precious\n")?;
        Ok(Self { root })
    }

    fn at(&self, rel: &str) -> PathBuf {
        self.root.join(rel)
    }

    fn session(&self) -> Result<Session, Box<dyn Error>> {
        let mut session = Session::new(false)?;
        session.cwd = self.root.join("box").into();
        let policy = SandboxPolicy {
            write_access: vec![self.root.join("box")].into(),
            ..SandboxPolicy::default()
        };
        session.set_ceiling(Confinement::pin(&policy, &self.root)?);
        Ok(session)
    }
}

impl Drop for World {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.root);
    }
}

fn run(session: &mut Session, script: &str) -> Result<(), Box<dyn Error>> {
    let (tx, rx) = channel();
    run_program(
        session,
        &shell_syntax::parse(script)?,
        &Base::capture(tx),
        &BUILTINS,
    );
    drop(rx);
    Ok(())
}

fn read(path: &Path) -> String {
    std::fs::read_to_string(path).unwrap_or_default()
}

#[test]
fn recursive_copy_never_writes_through_a_symlink_child_that_leaves_the_root() -> Test {
    let w = World::new("cp-child")?;
    std::fs::create_dir_all(w.at("box/src"))?;
    std::fs::write(w.at("box/src/x"), "attacker\n")?;
    std::fs::create_dir_all(w.at("box/dst/src"))?;
    symlink(w.at("outside/target"), w.at("box/dst/src/x"))?;
    run(&mut w.session()?, "cp -r src dst")?;
    assert_eq!(read(&w.at("outside/target")), "precious\n");
    Ok(())
}

#[test]
fn recursive_copy_with_preserve_never_chmods_through_a_symlink_child() -> Test {
    use std::os::unix::fs::PermissionsExt;
    let w = World::new("cp-preserve")?;
    std::fs::create_dir_all(w.at("box/src"))?;
    std::fs::write(w.at("box/src/x"), "attacker\n")?;
    std::fs::set_permissions(w.at("box/src/x"), std::fs::Permissions::from_mode(0o777))?;
    std::fs::set_permissions(
        w.at("outside/target"),
        std::fs::Permissions::from_mode(0o600),
    )?;
    std::fs::create_dir_all(w.at("box/dst/src"))?;
    symlink("../../../outside/target", w.at("box/dst/src/x"))?;
    run(&mut w.session()?, "cp -rp src dst")?;
    assert_eq!(read(&w.at("outside/target")), "precious\n");
    let mode = std::fs::metadata(w.at("outside/target"))?
        .permissions()
        .mode()
        & 0o777;
    assert_eq!(mode, 0o600);
    Ok(())
}

#[test]
fn rm_removes_the_link_it_names_not_a_file_the_link_points_at() -> Test {
    let w = World::new("rm-link")?;
    std::fs::write(w.at("box/keep"), "keep\n")?;
    symlink(w.at("box/keep"), w.at("outside/link"))?;
    run(
        &mut w.session()?,
        &format!("rm {}", w.at("outside/link").display()),
    )?;
    assert!(std::fs::symlink_metadata(w.at("outside/link")).is_ok());
    assert_eq!(read(&w.at("box/keep")), "keep\n");
    Ok(())
}

#[test]
fn a_symlink_inside_the_root_is_removed_without_touching_its_target() -> Test {
    let w = World::new("rm-inside-link")?;
    symlink(w.at("outside/target"), w.at("box/escape"))?;
    run(&mut w.session()?, "rm escape")?;
    assert!(std::fs::symlink_metadata(w.at("box/escape")).is_err());
    assert_eq!(read(&w.at("outside/target")), "precious\n");
    Ok(())
}

#[test]
fn writes_through_links_that_stay_inside_the_root_still_work() -> Test {
    let w = World::new("inside-link")?;
    std::fs::create_dir_all(w.at("box/real"))?;
    symlink("real", w.at("box/alias"))?;
    run(
        &mut w.session()?,
        "echo hi > alias/file; echo more | tee alias/other; mkdir -p alias/deep/er",
    )?;
    assert_eq!(read(&w.at("box/real/file")), "hi\n");
    assert_eq!(read(&w.at("box/real/other")), "more\n");
    assert!(w.at("box/real/deep/er").is_dir());
    Ok(())
}

#[test]
fn redirects_tee_mkdir_and_cp_refuse_dotdot_and_absolute_link_escapes() -> Test {
    let w = World::new("escapes")?;
    symlink(w.at("outside"), w.at("box/abs"))?;
    symlink("../outside", w.at("box/rel"))?;
    std::fs::write(w.at("box/src"), "payload\n")?;
    let mut s = w.session()?;
    run(
        &mut s,
        "echo p > abs/r1; echo p > rel/r2; echo p | tee abs/r3; mkdir -p abs/d rel/d; cp src abs/r4; cp src rel/r5; echo p > ../outside/r6; mv src rel/r7",
    )?;
    for name in ["r1", "r2", "r3", "r4", "r5", "r6", "r7", "d"] {
        assert!(!w.at(&format!("outside/{name}")).exists(), "{name} escaped");
    }
    assert!(w.at("box/src").exists());
    Ok(())
}
