use std::sync::atomic::{AtomicU32, Ordering};

use super::*;

impl Cgroups {
    pub(crate) fn at(base: PathBuf) -> Self {
        Self { base }
    }
}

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
    let group = cgroups.create("s-again", Mebibytes(2048)).unwrap();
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
        meminfo_total("MemFree: 1 kB\nMemTotal:       16384000 kB\n"),
        Some(Mebibytes(16000))
    );
    assert_eq!(meminfo_total("nothing"), None);
    let root = scratch();
    let leaf = root.join("a").join("b");
    fs::create_dir_all(&leaf).unwrap();
    assert_eq!(smallest_memory_max(&leaf, &root), None);
    fs::write(root.join("a").join("memory.max"), "max\n").unwrap();
    fs::write(leaf.join("memory.max"), (6u64 << 30).to_string()).unwrap();
    fs::write(root.join("memory.max"), (2u64 << 30).to_string()).unwrap();
    assert_eq!(smallest_memory_max(&leaf, &root), Some(Mebibytes(2048)));
    fs::remove_dir_all(&root).unwrap();
    assert!(memory_budget().is_some_and(|total| total.0 > 0));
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
    let chosen = choose_base(&own).unwrap();
    assert!(chosen.starts_with(&parent), "{}", chosen.display());
    assert!(chosen.exists());
    fs::remove_dir_all(&base).unwrap();
}

#[test]
fn a_second_adopter_reuses_an_empty_monitor_leaf() {
    let own = scratch();
    fs::create_dir(own.join("_monitor")).unwrap();
    fs::write(own.join("_monitor").join("cgroup.procs"), "").unwrap();
    let base = adopt_own(&own).unwrap();
    assert_eq!(base, own);
    fs::remove_dir_all(&own).unwrap();
}

#[test]
fn a_live_monitor_in_the_leaf_refuses_a_second_adopter() {
    let own = scratch();
    fs::create_dir(own.join("_monitor")).unwrap();
    fs::write(own.join("_monitor").join("cgroup.procs"), "4242\n").unwrap();
    assert!(adopt_own(&own).is_err());
    fs::remove_dir_all(&own).unwrap();
}
