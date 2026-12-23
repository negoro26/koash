use std::process::{Child, Command};
use std::sync::mpsc;
use std::thread;

use super::*;

#[expect(
    clippy::disallowed_methods,
    reason = "scratch sleep children stand in for what a session started"
)]
fn sleeper(script: &str) -> Child {
    Command::new("/bin/sh")
        .args(["-c", script])
        .spawn()
        .expect("spawn a sleeper")
}

#[test]
fn both_listings_hold_the_children_of_every_thread_and_no_grandchild() {
    let (done, wait) = mpsc::channel::<()>();
    let (started, child) = mpsc::channel();
    let holder = thread::spawn(move || {
        started.send(sleeper("sleep 30 & wait")).expect("send");
        let _ = wait.recv();
    });
    let mut mine = [
        child.recv().expect("child of the other thread"),
        sleeper("exec sleep 30"),
    ];
    let parent = mine[0].id();
    let grandchild = (0..500)
        .find_map(|_| {
            thread::sleep(std::time::Duration::from_millis(10));
            let listed =
                fs::read_to_string(format!("/proc/{parent}/task/{parent}/children")).ok()?;
            listed.trim().parse::<i32>().ok()
        })
        .map(Pid::from_raw)
        .expect("the shell starts its sleep");
    let listings = [listed_by_kernel(), scan_every_process()];
    let _ = nix::sys::signal::kill(grandchild, nix::sys::signal::Signal::SIGKILL);
    for child in &mut mine {
        let _ = child.kill();
        let _ = child.wait();
    }
    drop(done);
    holder.join().expect("join");
    for listing in listings {
        for child in &mine {
            assert!(listing.contains(&Pid::from_raw(child.id() as i32)));
        }
        assert!(!listing.contains(&grandchild));
    }
}
