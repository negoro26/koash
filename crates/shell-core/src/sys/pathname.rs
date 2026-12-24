use std::fs;
use std::path::Path;

use crate::state::budget::{Budget, Overrun};
use crate::state::options::Options;
use crate::sys::pattern::{Matcher, opens_group};

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    Raw,
    Value,
    Quoted,
    Break,
    Anchor,
    Joint,
}

#[derive(Clone, Copy, Debug)]
pub struct Sym {
    pub ch: char,
    pub kind: Kind,
}

pub fn has_meta(syms: &[Sym], extglob: bool) -> bool {
    syms.iter().any(|s| is_meta(*s))
        || (extglob
            && syms.windows(2).any(|pair| {
                opens_group(pair[0].ch, pair[1].ch) && pair.iter().all(|s| s.kind != Kind::Quoted)
            }))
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
                && let Some(pattern) = compile(segments[i + 1], options)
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
        let Some(pattern) = compile(segment, options) else {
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
    pattern: Matcher,
    dotglob: bool,
}

impl Compiled {
    fn matches(&self, name: &str) -> bool {
        if self.dotglob {
            self.pattern.matches(name)
        } else {
            self.pattern.matches_visible(name)
        }
    }
}

fn compile(segment: &[Sym], options: &Options) -> Option<Compiled> {
    if !has_meta(segment, options.extglob) {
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
        pattern: Matcher::compile(&runs, options.extglob, options.nocaseglob),
        dotglob: options.dotglob,
    })
}

#[cfg(test)]
#[path = "../../tests/unit/sys/pathname.rs"]
mod tests;
