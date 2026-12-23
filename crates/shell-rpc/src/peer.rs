use std::fs;
use std::os::unix::net::UnixStream;

use nix::sys::socket::{getsockopt, sockopt::PeerCredentials};
use nix::unistd::getpid;

const ATTEMPTS: usize = 8;

pub(crate) enum Origin {
    Outside,
    Session { supervisor: i32 },
    Unknown,
}

pub(crate) fn origin(stream: &UnixStream) -> Origin {
    getsockopt(stream, PeerCredentials).map_or(Origin::Unknown, |peer| trace(peer.pid()))
}

fn trace(pid: i32) -> Origin {
    if has_no_new_privs(pid) == Some(false) {
        return Origin::Outside;
    }
    let Some(above) = settled(|| supervisors(pid)) else {
        return Origin::Unknown;
    };
    let Some(&supervisor) = above.first() else {
        return Origin::Outside;
    };
    match settled(|| supervisors(getpid().as_raw())) {
        Some(mine) if mine.contains(&supervisor) => Origin::Outside,
        Some(_) => Origin::Session { supervisor },
        None => Origin::Unknown,
    }
}

fn settled<T>(mut walk: impl FnMut() -> Option<T>) -> Option<T> {
    (0..ATTEMPTS).find_map(|_| walk())
}

fn has_no_new_privs(pid: i32) -> Option<bool> {
    let status = fs::read_to_string(format!("/proc/{pid}/status")).ok()?;
    let flag = status
        .lines()
        .find_map(|line| line.strip_prefix("NoNewPrivs:"))?;
    Some(flag.trim() != "0")
}

struct Birth {
    parent: i32,
    started: u64,
}

fn birth(pid: i32) -> Option<Birth> {
    let stat = fs::read_to_string(format!("/proc/{pid}/stat")).ok()?;
    let mut fields = stat.rsplit_once(')')?.1.split_ascii_whitespace();
    Some(Birth {
        parent: fields.nth(1)?.parse().ok()?,
        started: fields.nth(17)?.parse().ok()?,
    })
}

fn is_supervisor(pid: i32) -> Option<bool> {
    let command = fs::read(format!("/proc/{pid}/cmdline")).ok()?;
    let mut words = command.split(|byte| *byte == 0);
    Some(words.next() == Some(b"koa") && words.next() == Some(b"--worker"))
}

fn supervisors(pid: i32) -> Option<Vec<i32>> {
    let mut found = Vec::new();
    let mut child = birth(pid)?;
    while child.parent > 1 {
        let parent = birth(child.parent)?;
        if parent.started > child.started {
            return None;
        }
        if is_supervisor(child.parent)? {
            found.push(child.parent);
        }
        child = parent;
    }
    Some(found)
}
