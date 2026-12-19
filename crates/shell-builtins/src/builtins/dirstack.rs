use shell_core::Session;
use shell_core::value::{Code, Column, Record, Rows, StructuredDiagnostic, Value, record};

use super::cd::{enter, resolve};
use super::common::usage_error;
use super::fs_ops::describe;
use crate::simple;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Run, Signature, TxPolicy};

record! {
    struct DirRow<'a> {
        index: u64,
        #[text] path: &'a str,
    }
}

static DIR_COLUMNS: &[Column] = <DirRow<'static> as Record>::COLUMNS;

static PUSHD_SIG: Signature = Signature {
    name: "pushd",
    description: "Push current directory onto the directory stack and change to DIR",
    columns: DIR_COLUMNS,
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

static POPD_SIG: Signature = Signature {
    name: "popd",
    description: "Pop top directory from the directory stack and change to it",
    columns: DIR_COLUMNS,
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

static DIRS_SIG: Signature = Signature {
    name: "dirs",
    description: "Print the directory stack on one line",
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

simple!(Pushd, &PUSHD_SIG, run_pushd);
simple!(Popd, &POPD_SIG, run_popd);
simple!(Dirs, &DIRS_SIG, run_dirs);

fn stack_top(session: &Session) -> Option<String> {
    session
        .dir_stack
        .last()
        .map(|p| p.to_string_lossy().to_string())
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
                .map(str::to_string)
                .ok_or(dir_error("pushd: OLDPWD not set"))?,
            false,
        ),
        [rotation] if is_rotation(rotation) => {
            return Err(usage_error(
                format!("pushd: {rotation}: stack rotation is not supported"),
                "pushd [DIR]",
            ));
        }
        [dir] => (dir.to_string(), false),
        _ => return Err(usage_error("pushd: too many arguments", "pushd [DIR]")),
    };
    let old = session.cwd.clone();
    change_dir(session, "pushd", &target)?;
    match swap_top {
        true => {
            if let Some(slot) = session.dir_stack.last_mut() {
                *slot = old;
            }
        }
        false => session.dir_stack.push(old),
    }
    render_stack(session)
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
    render_stack(session)
}

fn run_dirs(session: &mut Session, args: &[String]) -> Run {
    let parsed = Args::parse(&DIRS_SIG, args)?;
    if !parsed.operands.is_empty() {
        return Err(usage_error("dirs takes no arguments", "dirs"));
    }
    let home = session.vars.get_scalar("HOME").map(str::to_string);
    let abbreviate = |path: &str| -> String {
        match &home {
            Some(home) if !home.is_empty() => path
                .strip_prefix(home.as_str())
                .map_or_else(|| path.to_string(), |rest| format!("~{rest}")),
            _ => path.to_string(),
        }
    };
    let mut text = abbreviate(&session.cwd.to_string_lossy());
    for dir in session.dir_stack.iter().rev() {
        text.push(' ');
        text.push_str(&abbreviate(&dir.to_string_lossy()));
    }
    text.push('\n');
    Ok(Value::from_bytes(text.into_bytes()))
}

fn is_rotation(operand: &str) -> bool {
    operand
        .strip_prefix('+')
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn dir_error(message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Cd, message, None, None)
}

fn change_dir(session: &mut Session, who: &str, dir: &str) -> Result<(), StructuredDiagnostic> {
    let resolved = resolve(session, dir, true, false)
        .map_err(|e| dir_error(format!("{who}: {dir}: {}", describe(&e))))?;
    enter(session, resolved.path);
    Ok(())
}

fn render_stack(session: &Session) -> Result<Value, StructuredDiagnostic> {
    let mut rows = Rows::of::<DirRow>(session.dir_stack.len() + 1);
    let cwd = session.cwd.to_string_lossy();
    rows.push(&DirRow {
        index: 0,
        path: &cwd,
    });
    for (i, p) in session.dir_stack.iter().rev().enumerate() {
        let text = p.to_string_lossy();
        rows.push(&DirRow {
            index: (i + 1) as u64,
            path: &text,
        });
    }
    Ok(Value::from_batch(rows.finish()))
}
