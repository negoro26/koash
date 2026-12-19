use std::path::Path;

use globset::{GlobBuilder, GlobMatcher};
use ignore::WalkBuilder;
use shell_core::Session;
use shell_core::value::{Code, Record, Rows, StructuredDiagnostic, Value, record};

use super::common::{check_killed, resolve_path, usage_error};
use super::fs_ops::{child_label, describe, fail};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature};

record! {
    struct FindRow<'a> {
        ext: &'a str,
        kind: &'a str,
        #[text] path: &'a str,
        size: u64,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Dir,
    File,
}

impl Kind {
    fn of(is_dir: bool) -> Self {
        if is_dir { Self::Dir } else { Self::File }
    }

    fn text(self) -> &'static str {
        match self {
            Self::Dir => "dir",
            Self::File => "file",
        }
    }
}

struct Filter {
    kind: Option<Kind>,
    name: Option<GlobMatcher>,
}

impl Filter {
    fn accepts(&self, kind: Kind, name: &str) -> bool {
        self.kind.is_none_or(|want| want == kind)
            && self.name.as_ref().is_none_or(|glob| glob.is_match(name))
    }
}

fn row(display: &str, kind: Kind, size: u64) -> FindRow<'_> {
    FindRow {
        ext: Path::new(display)
            .extension()
            .and_then(|e| e.to_str())
            .unwrap_or(""),
        kind: kind.text(),
        path: display,
        size,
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
    columns: <FindRow<'static> as Record>::COLUMNS,
    strict_options: true,
    ..Signature::BASE
};

builtin!(Find, &SIGNATURE, run);

fn walk_error(err: &ignore::Error) -> Option<(&Path, &std::io::Error)> {
    match err {
        ignore::Error::WithPath { path, err } => err.io_error().map(|io| (path.as_path(), io)),
        ignore::Error::WithDepth { err, .. } => walk_error(err),
        _ => None,
    }
}

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let usage = "find [DIR...] [-type d|f] [-name GLOB] [-iname GLOB] [-maxdepth N] [--hidden]";
    let default_root = ["."];
    let roots: &[&str] = if args.operands.is_empty() {
        &default_root
    } else {
        &args.operands
    };
    let kind = match args.value("type") {
        None => None,
        Some("d" | "dir") => Some(Kind::Dir),
        Some("f" | "file") => Some(Kind::File),
        Some(other) => {
            return Err(usage_error(format!("find: unknown type '{other}'"), usage));
        }
    };
    let max_depth = args.number::<usize>(&SIGNATURE, "maxdepth")?;
    let name = match args.value("iname").or(args.value("name")) {
        None => None,
        Some(pattern) => {
            let glob = GlobBuilder::new(pattern)
                .case_insensitive(args.value("iname").is_some())
                .build()
                .map_err(|e| StructuredDiagnostic::new(Code::Glob, e.to_string(), None, None))?;
            Some(glob.compile_matcher())
        }
    };
    let filter = Filter { kind, name };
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
        let root_name = Path::new(label).file_name().map_or_else(
            || label.to_string(),
            |name| name.to_string_lossy().into_owned(),
        );
        let root_kind = Kind::of(meta.is_dir());
        if filter.accepts(root_kind, &root_name) {
            rows.push(&row(label, root_kind, meta.len()));
        }
        session.record_read(&root);
        let mut builder = WalkBuilder::new(&root);
        builder.hidden(!args.has("hidden"));
        if let Some(d) = max_depth {
            builder.max_depth(Some(d));
        }
        for entry_res in builder.build() {
            check_killed(session)?;
            let entry = match entry_res {
                Ok(entry) => entry,
                Err(err) => {
                    if let Some((path, io_err)) = walk_error(&err) {
                        let rel = path.strip_prefix(&root).unwrap_or(path);
                        let shown = child_label(label, &rel.to_string_lossy());
                        fail(
                            session,
                            Code::Find,
                            format!("find: '{shown}': {}", describe(io_err)),
                        );
                    }
                    continue;
                }
            };
            if entry.path() == root {
                continue;
            }
            let kind = Kind::of(entry.file_type().is_some_and(|t| t.is_dir()));
            if !filter.accepts(kind, &entry.file_name().to_string_lossy()) {
                continue;
            }
            let rel = entry.path().strip_prefix(&root).unwrap_or(entry.path());
            let display = child_label(label, &rel.to_string_lossy());
            let meta = match entry.metadata() {
                Ok(meta) => meta,
                Err(err) => {
                    if let Some((_, io_err)) = walk_error(&err) {
                        fail(
                            session,
                            Code::Find,
                            format!("find: '{display}': {}", describe(io_err)),
                        );
                    }
                    continue;
                }
            };
            rows.push(&row(&display, kind, meta.len()));
        }
    }
    Ok(Value::from_batch(rows.finish_or_empty()))
}
