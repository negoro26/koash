use std::fs;
use std::path::Path;

use crate::state::budget::{Budget, Overrun};
use crate::state::options::Options;
use crate::sys::pattern::Pattern;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Raw,
    Value,
    Quoted,
    Break,
    Anchor,
}

#[derive(Clone, Copy, Debug)]
pub struct Sym {
    pub ch: char,
    pub kind: Kind,
}

pub fn has_meta(syms: &[Sym]) -> bool {
    syms.iter().any(|s| is_meta(*s))
}

fn is_meta(sym: Sym) -> bool {
    sym.kind != Kind::Quoted && matches!(sym.ch, '*' | '?' | '[')
}

pub fn expand(
    syms: &[Sym],
    cwd: &Path,
    options: &Options,
    budget: &mut Budget,
) -> Result<Vec<String>, Overrun> {
    let dotglob = options.dotglob;
    let absolute = syms.first().is_some_and(|s| s.ch == '/');
    let mut segments: Vec<&[Sym]> = syms.split(|s| s.ch == '/').collect();
    if absolute {
        segments.remove(0);
    }
    let dir_only = segments.len() > 1 && segments.last().is_some_and(|s| s.is_empty());
    if dir_only {
        segments.pop();
    }

    let mut candidates = vec![String::from(if absolute { "/" } else { "" })];
    let mut tail_is_literal = false;
    let mut prefix_literal = true;
    let last = segments.len().saturating_sub(1);
    let mut i = 0;
    while i < segments.len() {
        let segment = segments[i];
        if options.globstar && is_globstar(segment) {
            if i != last && is_globstar(segments[i + 1]) {
                prefix_literal = false;
                i += 1;
                continue;
            }
            if i + 1 == last
                && let Some(pattern) = compile(segments[i + 1], dotglob, options.nocaseglob)
            {
                let mut next = Vec::new();
                for candidate in &candidates {
                    let walk = GlobWalk {
                        cwd,
                        dir_only,
                        symlink_leaves: !candidate.is_empty(),
                        dotglob,
                    };
                    globstar_match(&walk, candidate, &pattern, budget, &mut next)?;
                }
                candidates = next;
                prefix_literal = false;
                if candidates.is_empty() {
                    return Ok(candidates);
                }
                i += 2;
                continue;
            }
            let mut next = Vec::new();
            for candidate in &candidates {
                if i == last {
                    globstar_tail(
                        cwd,
                        candidate,
                        dir_only,
                        prefix_literal,
                        dotglob,
                        budget,
                        &mut next,
                    )?;
                } else {
                    globstar_dirs(
                        cwd,
                        candidate,
                        !candidate.is_empty(),
                        dotglob,
                        budget,
                        &mut next,
                    )?;
                }
            }
            candidates = next;
            prefix_literal = false;
            if candidates.is_empty() {
                return Ok(candidates);
            }
            i += 1;
            continue;
        }
        let Some(pattern) = compile(segment, dotglob, options.nocaseglob) else {
            let literal: String = segment.iter().map(|s| s.ch).collect();
            for candidate in &mut candidates {
                *candidate = join(candidate, &literal);
            }
            tail_is_literal = i == last;
            i += 1;
            continue;
        };
        prefix_literal = false;
        let needs_dir = i != last || dir_only;
        let mut next = Vec::new();
        for candidate in &candidates {
            let dir = cwd.join(if candidate.is_empty() { "." } else { candidate });
            budget.scan(1)?;
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            for entry in entries.flatten() {
                budget.scan(1)?;
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if pattern.matches(name) && (!needs_dir || is_dir(&entry, &dir)) {
                    let mut path = join(candidate, name);
                    if dir_only && i == last {
                        path.push('/');
                    }
                    budget.path(path.len())?;
                    next.push(path);
                }
            }
        }
        candidates = next;
        if candidates.is_empty() {
            return Ok(candidates);
        }
        i += 1;
    }

    if tail_is_literal {
        candidates.retain(|c| fs::symlink_metadata(cwd.join(c)).is_ok());
    }
    if dir_only && tail_is_literal {
        candidates.retain(|c| fs::metadata(cwd.join(c)).is_ok_and(|m| m.is_dir()));
        for candidate in &mut candidates {
            candidate.push('/');
        }
    }
    candidates.sort_unstable();
    candidates.dedup();
    Ok(candidates)
}

fn is_globstar(segment: &[Sym]) -> bool {
    segment.len() == 2
        && segment
            .iter()
            .all(|s| s.kind != Kind::Quoted && s.ch == '*')
}

fn globstar_dirs(
    cwd: &Path,
    base: &str,
    symlink_leaves: bool,
    dotglob: bool,
    budget: &mut Budget,
    out: &mut Vec<String>,
) -> Result<(), Overrun> {
    let start = cwd.join(if base.is_empty() { "." } else { base });
    if !fs::metadata(&start).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    budget.path(base.len())?;
    let mut stack = vec![base.to_string()];
    while let Some(dir) = stack.pop() {
        let dir_path = cwd.join(if dir.is_empty() { "." } else { &dir });
        budget.scan(1)?;
        let entries = fs::read_dir(&dir_path);
        if entries.is_ok() || dir != base {
            out.push(dir.clone());
        }
        let Ok(entries) = entries else {
            continue;
        };
        for entry in entries.flatten() {
            budget.scan(1)?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| dotglob || !n.starts_with('.')) else {
                continue;
            };
            match entry.file_type() {
                Ok(ft) if ft.is_dir() => {
                    budget.path(dir.len() + name.len() + 1)?;
                    stack.push(join(&dir, name));
                }
                Ok(ft) if ft.is_symlink() && symlink_leaves && is_dir(&entry, &dir_path) => {
                    budget.path(dir.len() + name.len() + 1)?;
                    out.push(join(&dir, name));
                }
                _ => {}
            }
        }
    }
    Ok(())
}

struct GlobWalk<'a> {
    cwd: &'a Path,
    dir_only: bool,
    symlink_leaves: bool,
    dotglob: bool,
}

fn is_dir_ft(ft: std::io::Result<fs::FileType>, entry: &fs::DirEntry, dir: &Path) -> bool {
    match ft {
        Ok(ft) if ft.is_symlink() => {
            fs::metadata(dir.join(entry.file_name())).is_ok_and(|m| m.is_dir())
        }
        Ok(ft) => ft.is_dir(),
        Err(_) => false,
    }
}

fn scan_leaf_dir(
    cwd: &Path,
    dir: &str,
    pattern: &Compiled,
    dir_only: bool,
    budget: &mut Budget,
    out: &mut Vec<String>,
) -> Result<(), Overrun> {
    let dir_path = cwd.join(if dir.is_empty() { "." } else { dir });
    budget.scan(1)?;
    let Ok(entries) = fs::read_dir(&dir_path) else {
        return Ok(());
    };
    for entry in entries.flatten() {
        budget.scan(1)?;
        let name = entry.file_name();
        let Some(name) = name.to_str() else {
            continue;
        };
        if pattern.matches(name) && (!dir_only || is_dir(&entry, &dir_path)) {
            let mut path = join(dir, name);
            if dir_only {
                path.push('/');
            }
            budget.path(path.len())?;
            out.push(path);
        }
    }
    Ok(())
}

fn globstar_match(
    walk: &GlobWalk<'_>,
    base: &str,
    pattern: &Compiled,
    budget: &mut Budget,
    out: &mut Vec<String>,
) -> Result<(), Overrun> {
    let start = walk.cwd.join(if base.is_empty() { "." } else { base });
    if !fs::metadata(&start).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    budget.path(base.len())?;
    let mut stack = vec![base.to_string()];
    while let Some(dir) = stack.pop() {
        let dir_path = walk.cwd.join(if dir.is_empty() { "." } else { &dir });
        budget.scan(1)?;
        let Ok(entries) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            budget.scan(1)?;
            let name = entry.file_name();
            let Some(name) = name.to_str() else {
                continue;
            };
            let ft = entry.file_type();
            let is_sub_dir = matches!(&ft, Ok(t) if t.is_dir());
            let is_symlink = matches!(&ft, Ok(t) if t.is_symlink());
            if pattern.matches(name)
                && (!walk.dir_only
                    || is_sub_dir
                    || (is_symlink && is_dir_ft(ft, &entry, &dir_path)))
            {
                let mut path = join(&dir, name);
                if walk.dir_only {
                    path.push('/');
                }
                budget.path(path.len())?;
                out.push(path);
            }
            if walk.dotglob || !name.starts_with('.') {
                if is_sub_dir {
                    let sub = join(&dir, name);
                    budget.path(sub.len())?;
                    stack.push(sub);
                } else if is_symlink && walk.symlink_leaves && is_dir(&entry, &dir_path) {
                    let sub = join(&dir, name);
                    budget.path(sub.len())?;
                    scan_leaf_dir(walk.cwd, &sub, pattern, walk.dir_only, budget, out)?;
                }
            }
        }
    }
    Ok(())
}

fn globstar_tail(
    cwd: &Path,
    base: &str,
    dir_only: bool,
    prefix_literal: bool,
    dotglob: bool,
    budget: &mut Budget,
    out: &mut Vec<String>,
) -> Result<(), Overrun> {
    if dir_only {
        let mut dirs = Vec::new();
        globstar_dirs(cwd, base, true, dotglob, budget, &mut dirs)?;
        out.extend(
            dirs.into_iter()
                .filter(|dir| !dir.is_empty())
                .map(|dir| if dir == "/" { dir } else { format!("{dir}/") }),
        );
        return Ok(());
    }
    let start = cwd.join(if base.is_empty() { "." } else { base });
    if !fs::metadata(&start).is_ok_and(|m| m.is_dir()) {
        return Ok(());
    }
    budget.path(base.len())?;
    let mut stack = vec![base.to_string()];
    let mut first = true;
    while let Some(dir) = stack.pop() {
        let dir_path = cwd.join(if dir.is_empty() { "." } else { &dir });
        budget.scan(1)?;
        let Ok(entries) = fs::read_dir(&dir_path) else {
            first = false;
            continue;
        };
        if first && !base.is_empty() {
            out.push(if prefix_literal && base != "/" {
                format!("{base}/")
            } else {
                base.to_string()
            });
        }
        first = false;
        for entry in entries.flatten() {
            budget.scan(1)?;
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| dotglob || !n.starts_with('.')) else {
                continue;
            };
            let path = join(&dir, name);
            budget.path(path.len())?;
            if entry.file_type().is_ok_and(|ft| ft.is_dir()) {
                stack.push(path.clone());
            }
            out.push(path);
        }
    }
    Ok(())
}

fn is_dir(entry: &fs::DirEntry, dir: &Path) -> bool {
    match entry.file_type() {
        Ok(ft) if ft.is_symlink() => {
            fs::metadata(dir.join(entry.file_name())).is_ok_and(|m| m.is_dir())
        }
        Ok(ft) => ft.is_dir(),
        Err(_) => false,
    }
}

fn join(base: &str, name: &str) -> String {
    if base.is_empty() {
        name.to_string()
    } else if base == "/" {
        format!("/{name}")
    } else {
        format!("{base}/{name}")
    }
}

struct Compiled {
    pattern: Pattern,
    dot_first: bool,
}

impl Compiled {
    fn matches(&self, name: &str) -> bool {
        (self.dot_first || !name.starts_with('.')) && self.pattern.matches(name)
    }
}

fn compile(segment: &[Sym], dotglob: bool, fold: bool) -> Option<Compiled> {
    if !has_meta(segment) {
        return None;
    }
    let mut runs: Vec<(String, bool)> = Vec::new();
    for sym in segment {
        let quoted = sym.kind == Kind::Quoted;
        match runs.last_mut() {
            Some((text, q)) if *q == quoted => text.push(sym.ch),
            _ => runs.push((sym.ch.to_string(), quoted)),
        }
    }
    let runs: Vec<(&str, bool)> = runs.iter().map(|(t, q)| (t.as_str(), *q)).collect();
    Some(Compiled {
        pattern: Pattern::compile(&runs).folded(fold),
        dot_first: dotglob || segment.first().is_some_and(|s| s.ch == '.'),
    })
}

#[cfg(test)]
mod tests {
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
}
