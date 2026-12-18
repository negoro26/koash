#![expect(
    clippy::disallowed_methods,
    reason = "cgroup control files belong to the server and are written by path; no agent names them"
)]
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::thread;
use std::time::Duration;

use crate::limits::PIDS_MAX;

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
    adopted: bool,
}

pub(crate) struct Group {
    dir: PathBuf,
}

fn own_path() -> Option<PathBuf> {
    let listing = fs::read_to_string("/proc/self/cgroup").ok()?;
    let line = listing.lines().find_map(|line| line.strip_prefix("0::"))?;
    Some(Path::new(ROOT).join(line.trim_start_matches('/')))
}

fn meminfo_mb(text: &str) -> Option<u64> {
    let line = text
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kib = line
        .trim()
        .trim_end_matches("kB")
        .trim()
        .parse::<u64>()
        .ok()?;
    Some(kib / 1024)
}

fn smallest_memory_max_mb(own: &Path, root: &Path) -> Option<u64> {
    own.ancestors()
        .take_while(|dir| dir.starts_with(root))
        .filter_map(|dir| fs::read_to_string(dir.join("memory.max")).ok())
        .filter_map(|text| text.trim().parse::<u64>().ok())
        .min()
        .map(|bytes| bytes >> 20)
}

pub(crate) fn memory_budget_mb() -> Option<u64> {
    let total = fs::read_to_string("/proc/meminfo")
        .ok()
        .and_then(|text| meminfo_mb(&text));
    let capped = own_path().and_then(|own| smallest_memory_max_mb(&own, Path::new(ROOT)));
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
    let monitor = own.join("monitor");
    fs::create_dir(&monitor)?;
    let moved = fs::write(monitor.join("cgroup.procs"), &me).and_then(|()| enable_controllers(own));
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
    let base = parent.join(format!("koash-{}-{}", pid_namespace(), std::process::id()));
    fs::create_dir(&base)?;
    if let Err(e) = enable_controllers(&base) {
        let _ = fs::remove_dir(&base);
        return Err(e);
    }
    let _ = fs::write(base.join("cpu.weight"), SESSION_CPU_WEIGHT);
    Ok(base)
}

fn is_session_group(name: &str) -> bool {
    name.starts_with("s-") || name.starts_with("x-")
}

fn in_a_session_group(own: &Path) -> bool {
    let named = own
        .file_name()
        .is_some_and(|name| is_session_group(&name.to_string_lossy()));
    let under_koash = own.parent().is_some_and(|parent| {
        parent
            .file_name()
            .is_some_and(|name| name.to_string_lossy().starts_with("koash-"))
    });
    named && under_koash
}

fn session_groups_remain(base: &Path) -> bool {
    let Ok(entries) = fs::read_dir(base) else {
        return false;
    };
    entries.flatten().any(|entry| {
        entry.path().is_dir() && is_session_group(&entry.file_name().to_string_lossy())
    })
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

fn choose_base(own: &Path) -> io::Result<(PathBuf, bool)> {
    if in_a_session_group(own) {
        return Err(io::Error::other(
            "this process already runs inside a koash session group",
        ));
    }
    if alone(own) {
        return match adopt_own(own) {
            Ok(base) => Ok((base, true)),
            Err(adopted) => sibling_of(own)
                .map(|base| (base, false))
                .map_err(|sibling| {
                    io::Error::other(format!("own scope: {adopted}; sibling group: {sibling}"))
                }),
        };
    }
    sibling_of(own).map(|base| (base, false))
}

impl Cgroups {
    #[cfg(test)]
    pub(crate) fn at(base: PathBuf) -> Self {
        Self {
            base,
            adopted: false,
        }
    }

    pub(crate) fn detect() -> Result<Self, String> {
        let own = own_path().ok_or("this process has no cgroup v2 path")?;
        if let Some(parent) = own.parent() {
            sweep_dead_siblings(parent, pid_namespace());
        }
        choose_base(&own)
            .map(|(base, adopted)| Self { base, adopted })
            .map_err(|e| e.to_string())
    }

    pub(crate) fn base(&self) -> &Path {
        &self.base
    }

    pub(crate) fn release(&self) {
        if !self.adopted || session_groups_remain(&self.base) {
            return;
        }
        let me = std::process::id().to_string();
        let _ = fs::write(self.base.join("cgroup.procs"), &me);
        let _ = fs::remove_dir(self.base.join("monitor"));
    }

    pub(crate) fn create(&self, name: &str, memory_mb: u64) -> io::Result<Group> {
        let dir = self.base.join(name);
        if dir.exists() {
            Group { dir: dir.clone() }.kill_and_remove();
        }
        fs::create_dir(&dir)?;
        let group = Group { dir };
        let configured = (|| {
            fs::write(
                group.file("memory.max"),
                group_bytes(memory_mb)?.to_string(),
            )?;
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

fn group_bytes(memory_mb: u64) -> io::Result<u64> {
    memory_mb
        .checked_mul(1 << 20)
        .ok_or_else(|| io::Error::other("the memory limit does not fit in bytes"))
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
            let _ = nix::sys::signal::kill(
                nix::unistd::Pid::from_raw(pid),
                nix::sys::signal::Signal::SIGKILL,
            );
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
mod tests {
    use std::sync::atomic::{AtomicU32, Ordering};

    use super::*;

    fn scratch() -> PathBuf {
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let dir = std::env::temp_dir().join(format!(
            "koa-cgroup-test-{}-{}",
            std::process::id(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn dead_pid() -> u32 {
        (1..u32::MAX)
            .rev()
            .find(|pid| !Path::new("/proc").join(pid.to_string()).exists())
            .unwrap()
    }

    #[test]
    fn the_sweep_removes_only_dead_monitors_of_its_own_pid_namespace() {
        let parent = scratch();
        let namespace = 4_026_531_836;
        let mine_dead = format!("koash-{namespace}-{}", dead_pid());
        let mine_live = format!("koash-{namespace}-{}", std::process::id());
        let foreign = format!("koash-{}-{}", namespace + 1, dead_pid());
        let legacy = format!("koash-{}", dead_pid());
        let unrelated = "keep-me".to_string();
        for name in [&mine_dead, &mine_live, &foreign, &legacy, &unrelated] {
            fs::create_dir_all(parent.join(name)).unwrap();
        }
        fs::create_dir_all(parent.join(&mine_dead).join("s-one")).unwrap();
        sweep_dead_siblings(&parent, namespace);
        assert!(!parent.join(&mine_dead).exists());
        for kept in [&mine_live, &foreign, &legacy, &unrelated] {
            assert!(parent.join(kept).exists(), "{kept}");
        }
        fs::remove_dir_all(&parent).unwrap();
    }

    #[test]
    fn a_stale_group_of_the_same_name_is_removed_before_the_new_one_is_made() {
        let base = scratch();
        fs::create_dir(base.join("s-again")).unwrap();
        let cgroups = Cgroups::at(base.clone());
        let group = cgroups.create("s-again", 2048).unwrap();
        let limit = fs::read_to_string(base.join("s-again").join("memory.max")).unwrap();
        assert_eq!(limit, (2048u64 << 20).to_string());
        drop(group);
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn kill_and_remove_deletes_an_empty_group_and_tolerates_a_missing_one() {
        let base = scratch();
        fs::create_dir(base.join("s-gone")).unwrap();
        let group = Group {
            dir: base.join("s-gone"),
        };
        group.kill_and_remove();
        assert!(!base.join("s-gone").exists());
        group.kill_and_remove();
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn the_memory_budget_is_the_smaller_of_ram_and_the_tightest_cgroup_above_us() {
        assert_eq!(
            meminfo_mb("MemFree: 1 kB\nMemTotal:       16384000 kB\n"),
            Some(16000)
        );
        assert_eq!(meminfo_mb("nothing"), None);
        let root = scratch();
        let leaf = root.join("a").join("b");
        fs::create_dir_all(&leaf).unwrap();
        assert_eq!(smallest_memory_max_mb(&leaf, &root), None);
        fs::write(root.join("a").join("memory.max"), "max\n").unwrap();
        fs::write(leaf.join("memory.max"), (6u64 << 30).to_string()).unwrap();
        fs::write(root.join("memory.max"), (2u64 << 30).to_string()).unwrap();
        assert_eq!(smallest_memory_max_mb(&leaf, &root), Some(2048));
        fs::remove_dir_all(&root).unwrap();
        assert!(memory_budget_mb().is_some_and(|mb| mb > 0));
    }

    #[test]
    fn the_pid_namespace_is_a_number_on_linux() {
        assert_ne!(pid_namespace(), 0);
    }

    #[test]
    fn a_monitor_inside_a_session_group_is_refused_a_base() {
        let base = scratch();
        let koash = base.join("koash-4026531836-4242");
        fs::create_dir_all(&koash).unwrap();
        for name in ["s-one", "x-two"] {
            let own = koash.join(name);
            fs::create_dir(&own).unwrap();
            let error = choose_base(&own).unwrap_err().to_string();
            assert!(error.contains("session group"), "{name}: {error}");
            fs::remove_dir(&own).unwrap();
        }
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_monitor_outside_any_session_group_takes_a_sibling_base() {
        let base = scratch();
        let parent = base.join("user-1000.scope");
        fs::create_dir_all(&parent).unwrap();
        fs::write(
            parent.join("cgroup.subtree_control"),
            "+memory +pids +cpu\n",
        )
        .unwrap();
        let own = parent.join("koa.scope");
        fs::create_dir(&own).unwrap();
        let (chosen, adopted) = choose_base(&own).unwrap();
        assert!(!adopted);
        assert!(chosen.starts_with(&parent), "{}", chosen.display());
        assert!(chosen.exists());
        fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn a_clean_exit_removes_the_monitor_group_only_when_no_session_groups_remain() {
        let own = scratch();
        fs::create_dir(own.join("monitor")).unwrap();
        let cgroups = Cgroups {
            base: own.clone(),
            adopted: true,
        };
        fs::create_dir(own.join("s-one")).unwrap();
        cgroups.release();
        assert!(
            own.join("monitor").exists(),
            "the monitor group went while a session group remained"
        );
        fs::remove_dir(own.join("s-one")).unwrap();
        cgroups.release();
        assert!(!own.join("monitor").exists());
        let sibling = scratch();
        fs::create_dir(sibling.join("monitor")).unwrap();
        Cgroups {
            base: sibling.clone(),
            adopted: false,
        }
        .release();
        assert!(
            sibling.join("monitor").exists(),
            "a sibling base keeps its tree"
        );
        fs::remove_dir_all(&own).unwrap();
        fs::remove_dir_all(&sibling).unwrap();
    }
}
