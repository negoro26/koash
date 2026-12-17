use std::fs;
use std::path::Path;

use crate::pattern::Pattern;
use crate::session::Options;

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

pub fn expand(syms: &[Sym], cwd: &Path, options: &Options) -> Vec<String> {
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
    for (i, segment) in segments.iter().enumerate() {
        if options.globstar && is_globstar(segment) {
            tail_is_literal = false;
            if i != last && is_globstar(segments[i + 1]) {
                prefix_literal = false;
                continue;
            }
            let mut next = Vec::new();
            for candidate in &candidates {
                if i == last {
                    globstar_tail(cwd, candidate, dir_only, prefix_literal, dotglob, &mut next);
                } else {
                    globstar_dirs(cwd, candidate, !candidate.is_empty(), dotglob, &mut next);
                }
            }
            candidates = next;
            prefix_literal = false;
            if candidates.is_empty() {
                return candidates;
            }
            continue;
        }
        let Some(pattern) = compile(segment, dotglob) else {
            let literal: String = segment.iter().map(|s| s.ch).collect();
            for candidate in &mut candidates {
                *candidate = join(candidate, &literal);
            }
            tail_is_literal = i == last;
            continue;
        };
        tail_is_literal = false;
        prefix_literal = false;
        let needs_dir = i != last || dir_only;
        let mut next = Vec::new();
        for candidate in &candidates {
            let dir = cwd.join(if candidate.is_empty() { "." } else { candidate });
            let Ok(entries) = fs::read_dir(&dir) else {
                continue;
            };
            let mut names: Vec<String> = Vec::new();
            for entry in entries.flatten() {
                let name = entry.file_name();
                let Some(name) = name.to_str() else {
                    continue;
                };
                if pattern.matches(name) && (!needs_dir || is_dir(&entry, &dir)) {
                    let mut name = name.to_owned();
                    if dir_only && i == last {
                        name.push('/');
                    }
                    names.push(name);
                }
            }
            next.extend(names.iter().map(|name| join(candidate, name)));
        }
        candidates = next;
        if candidates.is_empty() {
            return candidates;
        }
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
    candidates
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
    out: &mut Vec<String>,
) {
    let start = cwd.join(if base.is_empty() { "." } else { base });
    if !fs::metadata(&start).is_ok_and(|m| m.is_dir()) {
        return;
    }
    let mut stack = vec![base.to_string()];
    while let Some(dir) = stack.pop() {
        let dir_path = cwd.join(if dir.is_empty() { "." } else { &dir });
        let entries = fs::read_dir(&dir_path);
        if entries.is_ok() || dir != base {
            out.push(dir.clone());
        }
        let Ok(entries) = entries else {
            continue;
        };
        for entry in entries.flatten() {
            let name = entry.file_name();
            let Some(name) = name.to_str().filter(|n| dotglob || !n.starts_with('.')) else {
                continue;
            };
            match entry.file_type() {
                Ok(ft) if ft.is_dir() => stack.push(join(&dir, name)),
                Ok(ft) if ft.is_symlink() && symlink_leaves && is_dir(&entry, &dir_path) => {
                    out.push(join(&dir, name));
                }
                _ => {}
            }
        }
    }
}

fn globstar_tail(
    cwd: &Path,
    base: &str,
    dir_only: bool,
    prefix_literal: bool,
    dotglob: bool,
    out: &mut Vec<String>,
) {
    let mut dirs = Vec::new();
    globstar_dirs(cwd, base, dir_only, dotglob, &mut dirs);
    if dir_only {
        out.extend(
            dirs.into_iter()
                .filter(|dir| !dir.is_empty())
                .map(|dir| if dir == "/" { dir } else { format!("{dir}/") }),
        );
        return;
    }
    if !dirs.is_empty() && !base.is_empty() {
        out.push(if prefix_literal && base != "/" {
            format!("{base}/")
        } else {
            base.to_string()
        });
    }
    for dir in &dirs {
        let dir_path = cwd.join(if dir.is_empty() { "." } else { dir });
        let Ok(entries) = fs::read_dir(&dir_path) else {
            continue;
        };
        for entry in entries.flatten() {
            if let Some(name) = entry
                .file_name()
                .to_str()
                .filter(|n| dotglob || !n.starts_with('.'))
            {
                out.push(join(dir, name));
            }
        }
    }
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

fn compile(segment: &[Sym], dotglob: bool) -> Option<Compiled> {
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
        pattern: Pattern::compile(&runs),
        dot_first: dotglob || segment.first().is_some_and(|s| s.ch == '.'),
    })
}
