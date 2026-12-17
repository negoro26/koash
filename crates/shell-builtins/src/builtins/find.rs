use globset::GlobBuilder;
use ignore::WalkBuilder;
use shell_kernel::Session;
use shell_value::{Code, Rows, StructuredDiagnostic, Value, record};

use super::common::{check_killed, resolve_path, usage_error};
use super::fs_ops::{describe, fail};
use crate::args::Args;
use crate::builtin::{Flag, Run, Signature, builtin};

record! {
    struct FindRow<'a> {
        ext: &'a str,
        kind: &'a str,
        #[text] path: &'a str,
        size: u64,
    }
}

static SIGNATURE: Signature = Signature {
    name: "find",
    description: "Walk directory tree respecting ignore rules",
    flags: &[
        Flag::predicate("type", "d or dir, f or file").with_short('t'),
        Flag::predicate("name", "glob matched against the file name"),
        Flag::predicate("iname", "like -name, ignoring case"),
        Flag::predicate("maxdepth", "descend at most N levels"),
        Flag::long_switch("hidden", "include entries whose name starts with a dot"),
    ],
    columns: crate::builtin::columns!["path", "ext", "kind", "size"],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Find, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let usage = "find [DIR...] [-type d|f] [-name GLOB] [-iname GLOB] [-maxdepth N] [--hidden]";
    let default_root = ["."];
    let roots: &[&str] = if args.operands.is_empty() {
        &default_root
    } else {
        &args.operands
    };
    let want_dir = match args.value("type") {
        None => None,
        Some("d" | "dir") => Some(true),
        Some("f" | "file") => Some(false),
        Some(other) => {
            return Err(usage_error(format!("find: unknown type '{other}'"), usage));
        }
    };
    let max_depth = args.number::<usize>(&SIGNATURE, "maxdepth")?;
    let name_matcher = match args.value("iname").or(args.value("name")) {
        None => None,
        Some(pattern) => {
            let glob = GlobBuilder::new(pattern)
                .case_insensitive(args.value("iname").is_some())
                .build()
                .map_err(|e| StructuredDiagnostic::new(Code::Glob, e.to_string(), None, None))?;
            Some(glob.compile_matcher())
        }
    };
    let mut rows = Rows::of::<FindRow>(0);
    for &label in roots {
        let root = resolve_path(session, label);
        let meta = match std::fs::metadata(&root) {
            Ok(meta) => meta,
            Err(err) => {
                fail(
                    session,
                    Code::Find,
                    format!("find: '{label}': {}", describe(&err)),
                );
                continue;
            }
        };
        let is_dir = meta.is_dir();
        let root_name = std::path::Path::new(label)
            .file_name()
            .map(|name| name.to_string_lossy().into_owned())
            .unwrap_or_else(|| (*label).to_string());
        if want_dir.is_none_or(|want| want == is_dir)
            && name_matcher
                .as_ref()
                .is_none_or(|matcher| matcher.is_match(root_name.as_str()))
        {
            rows.push(&FindRow {
                ext: std::path::Path::new(label)
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or(""),
                kind: if is_dir { "dir" } else { "file" },
                path: label,
                size: meta.len(),
            });
        }
        session.record_read(&root);
        let mut builder = WalkBuilder::new(&root);
        builder.hidden(!args.has("hidden"));
        if let Some(d) = max_depth {
            builder.max_depth(Some(d));
        }
        for entry_res in builder.build() {
            check_killed(session)?;
            let Ok(entry) = entry_res else {
                continue;
            };
            if entry.path() == root {
                continue;
            }
            let is_dir = entry.file_type().is_some_and(|t| t.is_dir());
            if want_dir.is_some_and(|want| want != is_dir) {
                continue;
            }
            if let Some(matcher) = &name_matcher
                && !matcher.is_match(entry.file_name().to_string_lossy().as_ref())
            {
                continue;
            }
            let Ok(meta) = entry.metadata() else {
                continue;
            };
            let rel = entry
                .path()
                .strip_prefix(&root)
                .unwrap_or(entry.path())
                .to_string_lossy()
                .to_string();
            let display_path = format!("{}/{rel}", label.trim_end_matches('/'));
            rows.push(&FindRow {
                ext: entry
                    .path()
                    .extension()
                    .and_then(|e| e.to_str())
                    .unwrap_or(""),
                kind: if is_dir { "dir" } else { "file" },
                path: &display_path,
                size: meta.len(),
            });
        }
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
