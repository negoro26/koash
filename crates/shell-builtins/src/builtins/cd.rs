use std::fs;
use std::io;
use std::path::{Component, Path, PathBuf};

use nix::unistd::{AccessFlags, access};
use shell_core::Session;
use shell_core::value::{Code, StructuredDiagnostic, Value};
use shell_syntax::ast::Name;

use super::common::usage_error;
use super::fs_ops::describe;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "cd",
    description: "Change working directory",
    flags: &[
        Flag::short_switch(
            'L',
            "keep symlinks in the new directory as entered (default)",
        ),
        Flag::short_switch('P', "resolve symlinks in the new directory"),
    ],
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

const ENOENT: i32 = 2;
const ENOTDIR: i32 = 20;

struct Candidate {
    path: PathBuf,
    from_cdpath: bool,
}

enum Target<'a> {
    Home,
    Previous,
    Named(&'a str),
}

builtin!(Cd, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.operands.len() > 1 {
        return Err(usage_error("cd: too many arguments", "cd [-L|-P] [DIR]"));
    }
    let physical = args.last_of(&["L", "P"]) == Some("P");
    let operand = args.operands.first().copied();

    let target = match operand {
        None => Target::Home,
        Some("-") => Target::Previous,
        Some("") => return Err(cd_error("cd: null directory")),
        Some(dir) => Target::Named(dir),
    };
    let dir = match target {
        Target::Named(dir) => dir.to_string(),
        Target::Home | Target::Previous => {
            let var = if matches!(target, Target::Home) {
                "HOME"
            } else {
                "OLDPWD"
            };
            session
                .vars
                .get_scalar(var)
                .map(str::to_string)
                .ok_or_else(|| cd_error(format!("cd: {var} not set")))?
        }
    };

    let search = match target {
        Target::Named(_) => Search::Cdpath,
        _ => Search::Direct,
    };
    let mut variable_value = None;
    let resolved = match resolve(session, Path::new(&dir), search, physical) {
        Ok(resolved) => resolved,
        Err(e) => {
            variable_value = session
                .options
                .cdable_vars
                .then(|| session.vars.get_scalar(&dir).map(str::to_string))
                .flatten()
                .filter(|_| search == Search::Cdpath);
            match &variable_value {
                Some(value) => resolve(session, Path::new(value), Search::Cdpath, physical),
                None => Err(e),
            }
            .map_err(|e| cd_error(format!("cd: {dir}: {}", describe(&e))))?
        }
    };
    let text = variable_value
        .clone()
        .unwrap_or_else(|| resolved.path.to_string_lossy().to_string());
    enter(session, resolved.path);
    if matches!(target, Target::Previous) || resolved.from_cdpath || variable_value.is_some() {
        return Ok(Value::from_bytes(format!("{text}\n").into_bytes()));
    }
    Ok(Value::Empty)
}

pub(super) struct Resolved {
    pub(super) path: PathBuf,
    pub(super) from_cdpath: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Search {
    Cdpath,
    Direct,
}

pub(super) fn resolve(
    session: &Session,
    dir: &Path,
    search: Search,
    physical: bool,
) -> io::Result<Resolved> {
    let mut best: Option<io::Error> = None;
    let mut chosen = None;
    for candidate in candidates(session, dir, search) {
        let normalized = normalize(&candidate.path);
        match probe(&candidate.path).and_then(|()| probe(&normalized)) {
            Ok(()) => {
                chosen = Some((candidate, normalized));
                break;
            }
            Err(e) if e.kind() == io::ErrorKind::NotFound => {
                best.get_or_insert(e);
            }
            Err(e) if e.raw_os_error() == Some(ENOTDIR) => best = Some(e),
            Err(e) => {
                best = Some(e);
                break;
            }
        }
    }
    let Some((candidate, normalized)) = chosen else {
        return Err(best.unwrap_or_else(|| io::Error::from_raw_os_error(ENOENT)));
    };
    let path = if physical {
        candidate.path.canonicalize()?
    } else {
        normalized
    };
    Ok(Resolved {
        path,
        from_cdpath: candidate.from_cdpath,
    })
}

pub(super) fn enter(session: &mut Session, new_dir: PathBuf) {
    let old = session.cwd.to_string_lossy().to_string();
    for (name, value) in [
        ("OLDPWD", old),
        ("PWD", new_dir.to_string_lossy().to_string()),
    ] {
        if let Some(name) = Name::parse(name) {
            let _ = session.vars.set_scalar(&name, value);
            session.vars.set_exported(&name, true);
        }
    }
    session.cwd = new_dir.into();
}

fn cd_error(message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Cd, message, None, None)
}

fn probe(path: &Path) -> io::Result<()> {
    if !fs::metadata(path)?.is_dir() {
        return Err(io::Error::from_raw_os_error(ENOTDIR));
    }
    access(path, AccessFlags::X_OK).map_err(io::Error::from)
}

fn candidates(session: &Session, dir: &Path, search: Search) -> Vec<Candidate> {
    let cwd = &session.cwd;
    let relative_to_cwd = matches!(
        dir.components().next(),
        Some(Component::CurDir | Component::ParentDir)
    );
    if dir.is_absolute() {
        return vec![Candidate {
            path: PathBuf::from(dir),
            from_cdpath: false,
        }];
    }
    if relative_to_cwd || search == Search::Direct {
        return vec![Candidate {
            path: beside_what_is_left(cwd, dir),
            from_cdpath: false,
        }];
    }
    let cdpath = session
        .vars
        .get_scalar("CDPATH")
        .unwrap_or_default()
        .to_string();
    cdpath
        .split(':')
        .chain(std::iter::once(""))
        .map(|entry| {
            let here = entry.is_empty() || entry == ".";
            let base = if here {
                cwd.to_path_buf()
            } else {
                cwd.join(entry)
            };
            Candidate {
                path: base.join(dir),
                from_cdpath: !entry.is_empty(),
            }
        })
        .collect()
}

fn beside_what_is_left(cwd: &Path, dir: &Path) -> PathBuf {
    let (mut base, mut rest) = (cwd, dir);
    while let Ok(after) = rest.strip_prefix("..")
        && !base.exists()
        && let Some(parent) = base.parent()
    {
        (base, rest) = (parent, after);
    }
    base.join(rest)
}

fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for component in path.components() {
        match component {
            Component::CurDir => {}
            Component::ParentDir => {
                out.pop();
            }
            other => out.push(other),
        }
    }
    out
}
