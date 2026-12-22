#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use super::*;

fn raw(text: &str) -> Vec<Sym> {
    text.chars()
        .map(|ch| Sym {
            ch,
            kind: Kind::Raw,
        })
        .collect()
}

fn scratch(name: &str) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("koa-pathname-{}-{name}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(dir.join("sub")).unwrap();
    for n in 0..10 {
        fs::write(dir.join(format!("f{n}")), "").unwrap();
        fs::write(dir.join("sub").join(format!("g{n}")), "").unwrap();
    }
    dir
}

fn walk(syms: &[Sym], dir: &Path, options: &Options, budget: &mut Budget) -> Vec<String> {
    expand(syms, dir, options, budget).unwrap()
}

#[test]
fn more_matches_than_the_budget_is_an_error_and_fewer_is_not() {
    let dir = scratch("more_matches_than_th");
    let options = Options::default();
    let flat = raw("f*");
    let all = walk(&flat, &dir, &options, &mut Budget::with_path_limit(10));
    assert_eq!(all.len(), 10);
    let err = expand(&flat, &dir, &options, &mut Budget::with_path_limit(9)).unwrap_err();
    assert_eq!(err.limit, 9);

    let nested = raw("*/g*");
    let found = walk(&nested, &dir, &options, &mut Budget::with_path_limit(11));
    assert_eq!(found.len(), 10);
    assert!(expand(&nested, &dir, &options, &mut Budget::with_path_limit(10)).is_err());
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn globstar_stops_walking_at_the_budget() {
    let dir = scratch("globstar_stops_walki");
    let mut options = Options::default();
    options.globstar = true;
    let deep = raw("**/g*");
    assert!(expand(&deep, &dir, &options, &mut Budget::with_path_limit(5)).is_err());
    assert_eq!(
        walk(&deep, &dir, &options, &mut Budget::default()).len(),
        10
    );
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn expansions_sharing_a_budget_spend_one_allowance() {
    let dir = scratch("expansions_sharing_a");
    let options = Options::default();
    let flat = raw("f*");
    let mut shared = Budget::with_path_limit(15);
    assert_eq!(walk(&flat, &dir, &options, &mut shared).len(), 10);
    let err = expand(&flat, &dir, &options, &mut shared).unwrap_err();
    assert_eq!(err.limit, 15);
    let _ = fs::remove_dir_all(&dir);
}

#[test]
fn every_directory_read_is_charged_even_when_nothing_matches() {
    let dir = scratch("every_directory_read");
    let mut options = Options::default();
    options.globstar = true;
    let miss = raw("**/x/**/x");
    let mut budget = Budget::default();
    assert!(walk(&miss, &dir, &options, &mut budget).is_empty());
    let once = budget.scanned();
    assert!(once >= 21, "{once}");
    walk(&miss, &dir, &options, &mut budget);
    assert_eq!(budget.scanned(), 2 * once);
    let _ = fs::remove_dir_all(&dir);
}
