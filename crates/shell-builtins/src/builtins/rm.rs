use std::fs;

use shell_core::Session;
use shell_core::value::{Code, Value};

use super::common::{resolve_path, usage_error, what_if};
use super::fs_ops::{Remover, fail, fail_io, protected_root, writable};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

static SIGNATURE: Signature = Signature {
    name: "rm",
    description: "Remove files or directories",
    flags: &[
        Flag::switch('r', "recursive", "remove directories and their contents"),
        Flag::short_switch('R', "same as -r"),
        Flag::switch('f', "force", "ignore operands that do not exist"),
        Flag::switch('d', "dir", "remove empty directories"),
        Flag::switch('v', "verbose", "say what was removed"),
        Flag::long_switch("what-if", "preview removals without modifying disk"),
    ],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Rm, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    if args.operands.is_empty() {
        if args.has("f") {
            return Ok(Value::Empty);
        }
        return Err(usage_error(
            "rm: missing operand",
            "rm [-rfdv] [--what-if] FILE...",
        ));
    }
    let opts = Opts {
        recursive: args.has("r") || args.has("R"),
        force: args.has("f"),
        dir: args.has("d"),
        verbose: args.has("v"),
    };
    if args.has("what-if") {
        let plan = args.operands.iter().map(|&operand| {
            let detail = match fs::symlink_metadata(resolve_path(session, operand)) {
                Ok(meta) if meta.is_dir() && opts.recursive => "directory (recursive)",
                Ok(meta) if meta.is_dir() && opts.dir => "empty directory",
                Ok(meta) if meta.is_dir() => "error: is a directory",
                Ok(meta) if meta.is_symlink() => "symlink",
                Ok(_) => "file",
                Err(_) if opts.force => "missing (ignored by -f)",
                Err(_) => "error: no such file or directory",
            };
            ("remove", operand, detail.to_string())
        });
        return Ok(what_if(plan));
    }
    let mut out = Vec::new();
    for operand in &args.operands {
        remove_operand(session, operand, opts, &mut out);
    }
    Ok(Value::from_bytes(out))
}

#[derive(Clone, Copy)]
struct Opts {
    recursive: bool,
    force: bool,
    dir: bool,
    verbose: bool,
}

fn remove_operand(session: &mut Session, operand: &str, opts: Opts, out: &mut Vec<u8>) {
    let path = resolve_path(session, operand);
    let Some(place) = writable(session, &path) else {
        return;
    };
    let meta = match place.metadata(false) {
        Ok(meta) => meta,
        Err(_) if opts.force => return,
        Err(e) => {
            fail_io(session, Code::Rm, format!("cannot remove '{operand}'"), &e);
            return;
        }
    };
    if !meta.is_dir() {
        session.record_tree(&path);
        Remover::new(session, Code::Rm, opts.verbose, out).remove(&place, &path, operand, false);
        return;
    }
    if names_dot_or_dotdot(operand) {
        fail(
            session,
            Code::Rm,
            format!("refusing to remove '.' or '..' directory: skipping '{operand}'"),
        );
        return;
    }
    if (opts.recursive || opts.dir)
        && let Some(root) = protected_root(session, &path)
    {
        fail(
            session,
            Code::Rm,
            format!(
                "it is dangerous to operate recursively on '{operand}'; koa never removes {root}"
            ),
        );
        return;
    }
    if opts.recursive {
        session.record_tree(&path);
        Remover::new(session, Code::Rm, opts.verbose, out).remove(&place, &path, operand, true);
    } else if opts.dir {
        session.record_preimage(&path);
        Remover::new(session, Code::Rm, opts.verbose, out).remove(&place, &path, operand, false);
    } else {
        fail(
            session,
            Code::Rm,
            format!("cannot remove '{operand}': Is a directory"),
        );
    }
}

fn names_dot_or_dotdot(operand: &str) -> bool {
    matches!(
        operand.trim_end_matches('/').rsplit('/').next(),
        Some("." | "..")
    )
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
    )]
    use std::os::unix::fs::symlink;
    use std::path::Path;

    use super::*;

    fn session() -> Session {
        Session::new(false).unwrap()
    }

    #[test]
    fn the_filesystem_root_and_symlinks_to_it_are_protected() {
        let dir = std::env::temp_dir().join(format!("koa-rm-root-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        symlink("/", dir.join("rootlink")).unwrap();
        let s = session();
        assert!(protected_root(&s, Path::new("/")).is_some());
        assert!(protected_root(&s, Path::new("/.")).is_some());
        assert!(protected_root(&s, Path::new("/usr/..")).is_some());
        assert!(protected_root(&s, &dir.join("rootlink/")).is_some());
        assert!(protected_root(&s, &dir).is_none());
        assert!(protected_root(&s, Path::new("/nonexistent-koa-path")).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }
}
