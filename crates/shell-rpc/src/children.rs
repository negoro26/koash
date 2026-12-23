use std::fs;
use std::path::Path;

use nix::unistd::{Pid, getpid};

pub(crate) fn of_this_process() -> Vec<Pid> {
    if Path::new("/proc/thread-self/children").exists() {
        listed_by_kernel()
    } else {
        scan_every_process()
    }
}

fn listed_by_kernel() -> Vec<Pid> {
    let Ok(tasks) = fs::read_dir("/proc/self/task") else {
        return Vec::new();
    };
    let mut children = Vec::new();
    for task in tasks.flatten() {
        let listed = fs::read_to_string(task.path().join("children")).unwrap_or_default();
        let pids = listed.split_ascii_whitespace();
        children.extend(pids.filter_map(|pid| pid.parse().ok()).map(Pid::from_raw));
    }
    children
}

fn scan_every_process() -> Vec<Pid> {
    let me = getpid().as_raw();
    let Ok(entries) = fs::read_dir("/proc") else {
        return Vec::new();
    };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid = entry.file_name().to_str()?.parse::<i32>().ok()?;
            let stat = fs::read_to_string(entry.path().join("stat")).ok()?;
            let parent = stat.rsplit_once(')')?.1.split_whitespace().nth(1)?;
            (parent.parse() == Ok(me)).then(|| Pid::from_raw(pid))
        })
        .collect()
}

#[cfg(test)]
#[path = "../tests/unit/children.rs"]
mod tests;
