use std::path::{Path, PathBuf};

use shell_core::Session;
use shell_core::value::{Code, StructuredDiagnostic, Value};

use super::cd::{Search, enter, resolve};
use super::common::{all_digits, usage_error};
use super::fs_ops::describe;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

static PUSHD_SIG: Signature = Signature {
    name: "pushd",
    description: "Push current directory onto the directory stack and change to DIR",
    tx: TxPolicy::Skip,
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

static POPD_SIG: Signature = Signature {
    name: "popd",
    description: "Pop top directory from the directory stack and change to it",
    tx: TxPolicy::Skip,
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

static DIRS_SIG: Signature = Signature {
    name: "dirs",
    description: "Print the directory stack on one line",
    tx: TxPolicy::Skip,
    strict_options: true,
    options_first: true,
    ..Signature::BASE
};

simple!(Pushd, &PUSHD_SIG, run_pushd);
simple!(Popd, &POPD_SIG, run_popd);
simple!(Dirs, &DIRS_SIG, run_dirs);

fn stack_top(session: &Session) -> Option<PathBuf> {
    session.dir_stack.last().cloned()
}

fn run_pushd(session: &mut Session, args: &[String]) -> Run {
    let parsed = Args::parse(&PUSHD_SIG, args)?;
    let (target, swap_top) = match parsed.operands.as_slice() {
        [] => (
            stack_top(session).ok_or(StructuredDiagnostic::new(
                Code::Dirstack,
                "pushd: no other directory",
                None,
                None,
            ))?,
            true,
        ),
        [""] => return Err(dir_error("pushd: null directory")),
        ["-"] => (
            session
                .vars
                .get_scalar("OLDPWD")
                .filter(|d| !d.is_empty())
                .map(PathBuf::from)
                .ok_or(dir_error("pushd: OLDPWD not set"))?,
            false,
        ),
        [rotation] if is_rotation(rotation) => {
            return Err(usage_error(
                format!("pushd: {rotation}: stack rotation is not supported"),
                "pushd [DIR]",
            ));
        }
        [dir] => (PathBuf::from(dir), false),
        _ => return Err(usage_error("pushd: too many arguments", "pushd [DIR]")),
    };
    let old = session.cwd.to_path_buf();
    change_dir(session, "pushd", &target)?;
    match swap_top {
        true => {
            if let Some(slot) = session.dir_stack.last_mut() {
                *slot = old;
            }
        }
        false => session.dir_stack.push(old),
    }
    Ok(render_stack(session))
}

fn run_popd(session: &mut Session, args: &[String]) -> Run {
    let parsed = Args::parse(&POPD_SIG, args)?;
    if !parsed.operands.is_empty() {
        return Err(usage_error("popd takes no arguments", "popd"));
    }
    let Some(top) = stack_top(session) else {
        return Err(StructuredDiagnostic::new(
            Code::Dirstack,
            "popd: directory stack empty",
            None,
            None,
        ));
    };
    change_dir(session, "popd", &top)?;
    session.dir_stack.pop();
    Ok(render_stack(session))
}

fn run_dirs(session: &mut Session, args: &[String]) -> Run {
    let parsed = Args::parse(&DIRS_SIG, args)?;
    if !parsed.operands.is_empty() {
        return Err(usage_error("dirs takes no arguments", "dirs"));
    }
    Ok(render_stack(session))
}

fn is_rotation(operand: &str) -> bool {
    operand.strip_prefix('+').is_some_and(all_digits)
}

fn dir_error(message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Cd, message, None, None)
}

fn change_dir(session: &mut Session, who: &str, dir: &Path) -> Result<(), StructuredDiagnostic> {
    let resolved = resolve(session, dir, Search::Cdpath, false)
        .map_err(|e| dir_error(format!("{who}: {}: {}", dir.display(), describe(&e))))?;
    enter(session, resolved.path);
    Ok(())
}

fn render_stack(session: &Session) -> Value {
    let home = session.vars.get_scalar("HOME").filter(|h| h.len() > 1);
    let mut text = String::new();
    for dir in std::iter::once(&*session.cwd).chain(session.dir_stack.iter().rev().map(|d| &**d)) {
        if !text.is_empty() {
            text.push(' ');
        }
        let path = dir.to_string_lossy();
        match home.and_then(|home| path.strip_prefix(home)) {
            Some(rest) if rest.is_empty() || rest.starts_with('/') => {
                text.push('~');
                text.push_str(rest);
            }
            _ => text.push_str(&path),
        }
    }
    text.push('\n');
    Value::from_bytes(text.into_bytes())
}
