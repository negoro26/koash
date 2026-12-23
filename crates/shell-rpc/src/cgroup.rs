#![expect(
    clippy::disallowed_methods,
    reason = "cgroup control files belong to the server and are written by path; no agent names them"
)]
use std::ffi::CString;
use std::fs;
use std::io;
use std::os::fd::{AsFd, BorrowedFd};
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use nix::unistd::Pid;
use shell_core::sys::exec::restart_in_cgroup;

use crate::limits::PIDS_MAX;
use crate::mebibytes::Mebibytes;

const ROOT: &str = "/sys/fs/cgroup";
const CONTROLLERS: [&str; 2] = ["+memory +pids +cpu", "+memory +pids"];
const SESSION_CPU_WEIGHT: &str = "10";
const REMOVE_TRIES: usize = 100;
const REMOVE_PAUSE: Duration = Duration::from_millis(10);

fn enable_controllers(dir: &Path) -> io::Result<()> {
    let first = fs::write(dir.join("cgroup.subtree_control"), CONTROLLERS[0]);
    first.or_else(|_| fs::write(dir.join("cgroup.subtree_control"), CONTROLLERS[1]))
}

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

fn meminfo_total(text: &str) -> Option<Mebibytes> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib = line
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(Mebibytes::from_kib(kib))
}

fn smallest_memory_max(own: &Path, root: &Path) -> Option<Mebibytes> {
    own.ancestors()
        .take_while(|dir| dir.starts_with(root))
        .filter_map(|dir| fs::read_to_string(dir.join("memory.max")).ok())
        .filter_map(|text| text.trim().parse::<u64>().ok())
        .min()
        .map(Mebibytes::from_bytes)
}

pub(crate) fn memory_budget() -> Option<Mebibytes> {
    let total = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| meminfo_total(&text));
    let capped = own_path().and_then(|own| smallest_memory_max(&own, Path::new(ROOT)));
    [total, capped].into_iter().flatten().min()
}

fn pid_namespace() -> u64 {
    fs::read_link("/proc/self/ns/pid")
        .ok()
        .and_then(|link| {
            link.to_str()?
                .strip_prefix("pid:[")?
                .strip_suffix(']')?
                .parse()
                .ok()
        })
        .unwrap_or(0)
}

fn alone(cgroup: &Path) -> bool {
    let me = std::process::id().to_string();
    fs::read_to_string(cgroup.join("cgroup.procs"))
        .is_ok_and(|procs| procs.split_whitespace().all(|pid| pid == me))
}

fn adopt_own(own: &Path) -> io::Result<PathBuf> {
    let me = std::process::id().to_string();
    let monitor = own.join("_monitor");
    let made = match fs::create_dir(&monitor) {
        Ok(()) => true,
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
            if !fs::read_to_string(monitor.join("cgroup.procs"))?
                .trim()
                .is_empty()
            {
                return Err(e);
            }
            false
        }
        Err(e) => return Err(e),
    };
    let moved = fs::write(monitor.join("cgroup.procs"), &me).and_then(|()| enable_controllers(own));
    if let Err(e) = moved {
        let _ = fs::write(own.join("cgroup.procs"), &me);
        if made {
            let _ = fs::remove_dir(&monitor);
        }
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
    let base = parent.join(format!("koash-{}-{}", pid_namespace(), std::process::id()));
    fs::create_dir(&base)?;
    if let Err(e) = enable_controllers(&base) {
        let _ = fs::remove_dir(&base);
        return Err(e);
    }
    let _ = fs::write(base.join("cpu.weight"), SESSION_CPU_WEIGHT);
    Ok(base)
}

fn in_a_session_group(own: &Path) -> bool {
    let named = own
        .file_name()
        .is_some_and(|name| name.to_string_lossy().starts_with("s-"));
    let under_koash = own.parent().is_some_and(|parent| {
        parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("koash-"))
    });
    named && under_koash
}

fn sweep_dead_siblings(parent: &Path, namespace: u64) {
    let Ok(entries) = fs::read_dir(parent) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name();
        let Some(pid) = name
            .to_str()
            .and_then(|name| name.strip_prefix("koash-"))
            .and_then(|rest| rest.split_once('-'))
            .filter(|(owner, _)| owner.parse() == Ok(namespace))
            .and_then(|(_, pid)| pid.parse::<u32>().ok())
        else {
            continue;
        };
        if Path::new("/proc").join(pid.to_string()).exists() {
            continue;
        }
        if let Ok(sessions) = fs::read_dir(entry.path()) {
            for session in sessions.flatten().filter(|s| s.path().is_dir()) {
                Group {
                    dir: session.path(),
                }
                .kill_and_remove();
            }
        }
        Group { dir: entry.path() }.kill_and_remove();
    }
}

fn choose_base(own: &Path) -> io::Result<PathBuf> {
    if in_a_session_group(own) {
        return Err(io::Error::other(
            "this process already runs inside a koash session group",
        ));
    }
    if alone(own) {
        return adopt_own(own).or_else(|adopted| {
            sibling_of(own).map_err(|sibling| {
                io::Error::other(format!("own scope: {adopted}; sibling group: {sibling}"))
            })
        });
    }
    sibling_of(own)
}

impl Cgroups {
    pub(crate) fn detect() -> Result<Self, String> {
        let own = own_path().ok_or("this process has no cgroup v2 path")?;
        choose_base(&own)
            .map(|base| Self { base })
            .map_err(|e| e.to_string())
    }

    pub(crate) fn sweep_siblings(&self) {
        let Some(parent) = self.base.parent() else {
            return;
        };
        if let Ok(claim) = fs::File::open(parent)
            && claim.try_lock().is_ok()
        {
            sweep_dead_siblings(parent, pid_namespace());
        }
    }

    pub(crate) fn leave(&self) {
        let _ = fs::remove_dir(&self.base);
    }

    pub(crate) fn base(&self) -> &Path {
        &self.base
    }

    pub(crate) fn create(&self, name: &str, memory: Mebibytes) -> io::Result<Group> {
        let bytes = memory
            .bytes()
            .ok_or_else(|| io::Error::other("the memory limit does not fit in bytes"))?;
        let dir = self.base.join(name);
        if dir.exists() {
            Group { dir: dir.clone() }.kill_and_remove();
        }
        fs::create_dir(&dir)?;
        let group = Group { dir };
        let configured = (|| {
            fs::write(group.file("memory.max"), bytes.to_string())?;
            match fs::write(group.file("memory.swap.max"), "0") {
                Err(e) if e.kind() != io::ErrorKind::NotFound => return Err(e),
                _ => {}
            }
            fs::write(group.file("memory.oom.group"), "1")?;
            fs::write(group.file("pids.max"), PIDS_MAX.to_string())?;
            let _ = fs::write(group.file("cpu.weight"), SESSION_CPU_WEIGHT);
            Ok(())
        })();
        if let Err(e) = configured {
            group.kill_and_remove();
            return Err(e);
        }
        Ok(group)
    }
}

impl Group {
    fn file(&self, name: &str) -> PathBuf {
        self.dir.join(name)
    }

    pub(crate) fn start(
        &self,
        args: &[CString],
        env: &[CString],
        stdin: BorrowedFd<'_>,
        stdout: BorrowedFd<'_>,
    ) -> io::Result<Pid> {
        let group = fs::File::open(&self.dir)?;
        restart_in_cgroup(group.as_fd(), args, env, stdin, stdout)
    }

    pub(crate) fn dir(&self) -> &Path {
        &self.dir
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

    fn kill_members(&self) {
        let kill = self.file("cgroup.kill");
        if kill.exists() && fs::write(kill, "1").is_ok() {
            return;
        }
        let members = fs::read_to_string(self.file("cgroup.procs")).unwrap_or_default();
        for pid in members
            .split_whitespace()
            .filter_map(|pid| pid.parse::<i32>().ok())
        {
            let _ = nix::sys::signal::kill(Pid::from_raw(pid), nix::sys::signal::Signal::SIGKILL);
        }
    }

    pub(crate) fn kill_and_remove(&self) {
        for _ in 0..REMOVE_TRIES {
            self.kill_members();
            if fs::remove_dir(&self.dir).is_ok() || !self.dir.exists() {
                return;
            }
            thread::sleep(REMOVE_PAUSE);
        }
    }
}

#[cfg(test)]
#[path = "../tests/unit/cgroup.rs"]
mod tests;
