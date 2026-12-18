#![expect(
    clippy::disallowed_methods,
    reason = "cgroup control files belong to the server and are written by path; no agent names them"
)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

use crate::limits::PIDS_MAX;

const ROOT: &str = "/sys/fs/cgroup";
const CONTROLLERS: &str = "+memory +pids";

pub(crate) struct Cgroups {
    base: PathBuf,
}

pub(crate) struct Group {
    dir: PathBuf,
}

fn own_path() -> Option<PathBuf> {
    let listing = fs::read_to_string("/proc/self/cgroup").ok()?;
    let line = listing.lines().find_map(|line| line.strip_prefix("0::"))?;
    Some(Path::new(ROOT).join(line.trim_start_matches('/')))
}

fn alone(cgroup: &Path) -> bool {
    let me = std::process::id().to_string();
    fs::read_to_string(cgroup.join("cgroup.procs"))
        .is_ok_and(|procs| procs.split_whitespace().all(|pid| pid == me))
}

fn adopt_own(own: &Path) -> io::Result<PathBuf> {
    let me = std::process::id().to_string();
    let monitor = own.join("monitor");
    fs::create_dir(&monitor)?;
    let moved = fs::write(monitor.join("cgroup.procs"), &me)
        .and_then(|()| fs::write(own.join("cgroup.subtree_control"), CONTROLLERS));
    if let Err(e) = moved {
        let _ = fs::write(own.join("cgroup.procs"), &me);
        let _ = fs::remove_dir(&monitor);
        return Err(e);
    }
    Ok(own.to_path_buf())
}

fn sibling_of(own: &Path) -> io::Result<PathBuf> {
    let parent = own
        .parent()
        .ok_or_else(|| io::Error::other("no parent cgroup"))?;
    let enabled = fs::read_to_string(parent.join("cgroup.subtree_control"))?;
    if !(enabled.contains("memory") && enabled.contains("pids")) {
        return Err(io::Error::other(
            "the parent does not delegate memory and pids",
        ));
    }
    let base = parent.join(format!("koash-{}", std::process::id()));
    fs::create_dir(&base)?;
    if let Err(e) = fs::write(base.join("cgroup.subtree_control"), CONTROLLERS) {
        let _ = fs::remove_dir(&base);
        return Err(e);
    }
    Ok(base)
}

fn sweep_dead_siblings(parent: &Path) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix("koash-"))
            .and_then(|pid| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if Path::new("/proc").join(pid.to_string()).exists() {
            continue;
        }
        if let Ok(sessions) = fs::read_dir(entry.path()) {
            for session in sessions.flatten() {
                let _ = fs::remove_dir(session.path());
            }
        }
        let _ = fs::remove_dir(entry.path());
    }
}

impl Cgroups {
    pub(crate) fn detect() -> Option<Self> {
        let own = own_path()?;
        if let Some(parent) = own.parent() {
            sweep_dead_siblings(parent);
        }
        let base = if alone(&own) {
            adopt_own(&own).or_else(|_| sibling_of(&own))
        } else {
            sibling_of(&own)
        };
        base.ok().map(|base| Self { base })
    }

    pub(crate) fn create(&self, number: u64, memory_mb: u64) -> Option<Group> {
        let dir = self.base.join(format!("sess-{number}"));
        fs::create_dir(&dir).ok()?;
        let group = Group { dir };
        let configured = fs::write(group.file("memory.max"), (memory_mb << 20).to_string())
            .and_then(|()| fs::write(group.file("memory.oom.group"), "1"))
            .and_then(|()| fs::write(group.file("pids.max"), PIDS_MAX.to_string()));
        let _ = fs::write(group.file("memory.swap.max"), "0");
        if configured.is_err() {
            group.remove();
            return None;
        }
        Some(group)
    }
}

impl Group {
    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub(crate) fn admit(&self, pid: u32) -> io::Result<()> {
        fs::write(self.file("cgroup.procs"), pid.to_string())
    }

    pub(crate) fn hit_memory_limit(&self) -> bool {
        fs::read_to_string(self.file("memory.events")).is_ok_and(|events| {
            events.lines().any(|line| {
                line.split_once(' ').is_some_and(|(name, count)| {
                    name == "oom_kill" && count.trim().parse::<u64>().is_ok_and(|n| n > 0)
                })
            })
        })
    }

    pub(crate) fn remove(&self) {
        let _ = fs::remove_dir(&self.dir);
    }
}
