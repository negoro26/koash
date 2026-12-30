use std::collections::HashSet;
use std::ops::ControlFlow;

use shell_core::exec::walk::{Node, walk_items};
use shell_core::exec::{
    NETWORK_COMMANDS, Registry as BuiltinRegistry, expand_words_without_effects, writes_file,
};
use shell_core::{ExecOptions, SandboxPolicy, Session, discards_output};
use shell_syntax::Program;
use shell_syntax::ast::{
    Command, Compound, CompoundKind, ListItem, ListOp, Redirection, SimpleCommand, Word, WordPart,
};

const MUTATING_COMMANDS: [&str; 8] = [
    "rm", "mv", "cp", "mkdir", "touch", "chmod", "chown", "patch",
];
const RUNS_PROGRAMS: [&str; 2] = ["find", "env"];
const DYNAMIC_COMMANDS: [&str; 3] = ["eval", "source", "."];

pub(super) fn check_policy(
    session: &mut Session,
    program: &Program,
    policy: &SandboxPolicy,
    builtins: &'static dyn BuiltinRegistry,
) -> Option<String> {
    if !policy.restricted() {
        return None;
    }
    if let Err(reason) = policy.enforceable() {
        return Some(reason);
    }
    let defined = defined_functions(&program.items);
    walk_items(&program.items, &mut |node| match node {
        Node::Command(simple) => check_command(session, simple, policy, &defined, builtins),
        Node::Redirections(redirs) => check_redirections(session, redirs, policy),
    })
    .break_value()
}

fn check_redirections(
    session: &mut Session,
    redirs: &[Redirection],
    policy: &SandboxPolicy,
) -> ControlFlow<String> {
    for redir in redirs.iter().filter(|r| writes_file(r)) {
        if policy.dry_run {
            return ControlFlow::Break("file redirection blocked in dry_run mode".to_string());
        }
        if policy.write_access.is_restricted() {
            let target =
                match expand_words_without_effects(session, std::slice::from_ref(&redir.target)) {
                    Ok(words) => words.concat(),
                    Err(reason) => return unexpandable(reason),
                };
            if !discards_output(&session.cwd.join(&target)) {
                check_path(session, &target, "write to", policy)?;
            }
        }
    }
    ControlFlow::Continue(())
}

/// The functions that later commands can call. A definition in a pipeline or in the background
/// stays in a subshell, and there the name still means the program for everything after it.
fn defined_functions(items: &[ListItem]) -> HashSet<String> {
    let mut names = HashSet::new();
    for item in items {
        if item.op == Some(ListOp::Background) {
            continue;
        }
        match item.pipeline.commands.as_slice() {
            [Command::Function(def)] => {
                names.insert(def.name.to_string());
            }
            [
                Command::Compound(Compound {
                    kind: CompoundKind::Brace(items),
                    ..
                }),
            ] => names.extend(defined_functions(items)),
            _ => {}
        }
    }
    names
}

fn static_text(word: &Word) -> Option<String> {
    fn part(piece: &WordPart, out: &mut String) -> bool {
        match piece {
            WordPart::Literal { text, .. } | WordPart::SingleQuoted { text, .. } => {
                out.push_str(text);
                true
            }
            WordPart::Escaped { ch, .. } => {
                out.push(*ch);
                true
            }
            WordPart::DoubleQuoted { parts, .. } => parts.iter().all(|p| part(p, out)),
            _ => false,
        }
    }
    let mut text = String::new();
    word.parts
        .iter()
        .all(|p| part(p, &mut text))
        .then_some(text)
}

fn unvouched_command(
    session: &Session,
    simple: &SimpleCommand,
    defined: &HashSet<String>,
    builtins: &'static dyn BuiltinRegistry,
) -> Option<String> {
    let mut words = simple.words.iter();
    loop {
        let word = words.next()?;
        let Some(name) = static_text(word) else {
            return Some("a command whose name is only known at run time".to_string());
        };
        match name.as_str() {
            "exec" => {
                let known: Vec<String> = words.clone().map_while(static_text).collect();
                match ExecOptions::parse(&known) {
                    Ok((_, 0)) => {}
                    Ok((_, used)) => drop(words.nth(used - 1)),
                    Err(problem) => return Some(problem),
                }
            }
            "command" | "builtin" | "-p" => continue,
            _ => {
                let known = builtins.lookup(&name).is_some()
                    || defined.contains(&name)
                    || session.function(&name).is_some();
                if !known {
                    return Some(format!("external program `{name}`"));
                }
                let rest: Option<Vec<String>> = words.map(static_text).collect();
                let runs_programs = RUNS_PROGRAMS.contains(&name.as_str());
                return match rest {
                    Some(args) if builtins.would_defer(&name, &args) => Some(format!(
                        "`{name}` with an option koa leaves to the real program"
                    )),
                    None if runs_programs => {
                        Some(format!("`{name}` with arguments only known at run time"))
                    }
                    _ => None,
                };
            }
        }
    }
}

fn check_command(
    session: &mut Session,
    simple: &SimpleCommand,
    policy: &SandboxPolicy,
    defined: &HashSet<String>,
    builtins: &'static dyn BuiltinRegistry,
) -> ControlFlow<String> {
    if policy.dry_run
        && let Some(what) = unvouched_command(session, simple, defined, builtins)
    {
        return ControlFlow::Break(format!(
            "{what} cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
        ));
    }
    let args = match expand_words_without_effects(session, &simple.words) {
        Ok(args) => args,
        Err(reason) => return unexpandable(reason),
    };
    let mut rest = args.as_slice();
    while let Some((first, tail)) = rest.split_first()
        && (first == "command" || first == "builtin" || first == "exec")
    {
        rest = match ExecOptions::parse(tail) {
            Ok((_, used)) if first == "exec" => &tail[used..],
            _ => tail.strip_prefix(&["-p".to_string()]).unwrap_or(tail),
        };
    }
    let prog = rest.first().map(String::as_str).unwrap_or("");

    if policy.dry_run {
        let operands = rest.get(1..).unwrap_or_default();
        if builtins.would_defer(prog, operands) {
            return ControlFlow::Break(format!(
                "`{prog}` with an option koa leaves to the real program cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
            ));
        }
        if let Some(refusal) = builtins.dry_run_read_refusal(session, prog, operands) {
            return ControlFlow::Break(format!("{refusal}; blocked by dry_run"));
        }
        if builtins.runs_system_program_on_text(prog, operands) {
            return ControlFlow::Break(format!(
                "`{prog}` runs the real program on text input and cannot be vouched for in dry_run mode; only koa builtins and shell functions run"
            ));
        }
    }
    if DYNAMIC_COMMANDS.contains(&prog) {
        return ControlFlow::Break(format!(
            "`{prog}` runs code that policy cannot check; blocked by dry_run/allow_network/writable_paths"
        ));
    }
    if !policy.allow_network && NETWORK_COMMANDS.contains(&prog) {
        return ControlFlow::Break(format!("network command `{prog}` blocked by policy"));
    }
    let mutating = MUTATING_COMMANDS.contains(&prog);
    if policy.dry_run && mutating {
        return ControlFlow::Break(format!(
            "mutating operation `{prog}` blocked in dry_run mode"
        ));
    }
    check_redirections(session, &simple.redirections, policy)?;
    if mutating && policy.write_access.is_restricted() {
        for arg in rest.iter().skip(1).filter(|a| !a.starts_with('-')) {
            check_path(session, arg, "mutation of", policy)?;
        }
    }
    ControlFlow::Continue(())
}

fn unexpandable(reason: String) -> ControlFlow<String> {
    ControlFlow::Break(format!("{reason}; policy cannot check the command"))
}

fn check_path(
    session: &Session,
    raw: &str,
    verb: &str,
    policy: &SandboxPolicy,
) -> ControlFlow<String> {
    let target = session.cwd.join(raw);
    if policy.permits_write(&target) {
        ControlFlow::Continue(())
    } else {
        ControlFlow::Break(format!(
            "{verb} `{}` outside writable_paths",
            target.display()
        ))
    }
}
