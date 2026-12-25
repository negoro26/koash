use std::fs::FileType;
use std::os::unix::fs::FileTypeExt;
use std::path::Path;

use ignore::WalkBuilder;
use shell_core::Session;
use shell_core::sys::pattern::Pattern;
use shell_core::value::{Code, Record, Rows, Value, record};

use super::common::{check_killed, metadata_operand, usage_error};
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
    Symlink,
    Fifo,
    Socket,
    Block,
    Char,
}

impl Kind {
    fn of(file_type: FileType) -> Self {
        if file_type.is_dir() {
            Self::Dir
        } else if file_type.is_file() {
            Self::File
        } else if file_type.is_symlink() {
            Self::Symlink
        } else if file_type.is_fifo() {
            Self::Fifo
        } else if file_type.is_socket() {
            Self::Socket
        } else if file_type.is_block_device() {
            Self::Block
        } else {
            Self::Char
        }
    }

    fn parse(name: &str) -> Option<Self> {
        Some(match name {
            "d" | "dir" => Self::Dir,
            "f" | "file" => Self::File,
            "l" | "symlink" => Self::Symlink,
            "p" => Self::Fifo,
            "s" => Self::Socket,
            "b" => Self::Block,
            "c" => Self::Char,
            _ => return None,
        })
    }

    fn list(names: &str) -> Option<Vec<Self>> {
        let kinds: Vec<Self> = names.split(',').map(Self::parse).collect::<Option<_>>()?;
        let repeated = |(at, kind)| kinds[..at].contains(kind);
        (!kinds.iter().enumerate().any(repeated)).then_some(kinds)
    }

    fn text(self) -> &'static str {
        match self {
            Self::Dir => "dir",
            Self::File => "file",
            Self::Symlink => "symlink",
            Self::Fifo => "fifo",
            Self::Socket => "socket",
            Self::Block => "block",
            Self::Char => "char",
        }
    }
}

struct Filter {
    kinds: Option<Vec<Kind>>,
    names: Vec<Pattern>,
}

impl Filter {
    fn accepts(&self, kind: Kind, name: &str) -> bool {
        let wanted = self.kinds.as_ref();
        wanted.is_none_or(|kinds| kinds.contains(&kind))
            && self.names.iter().all(|pattern| pattern.matches(name))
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
    description: "Walk directory tree, hidden and ignored entries included",
    flags: &[
        Flag::predicate(
            "type",
            "d or dir, f or file, l or symlink, p, s, b, c, or a list like f,l",
        )
        .with_short('t'),
        Flag::predicate("name", "glob matched against the file name"),
        Flag::predicate("iname", "like -name, ignoring case"),
        Flag::predicate("maxdepth", "descend at most N levels"),
    ],
    columns: <FindRow<'static> as Record>::COLUMNS,
    strict_options: true,
    ..Signature::BASE
};

builtin!(
    Find,
    &SIGNATURE,
    run,
    unsupported_option = beyond_these_tests
);

fn beyond_these_tests(sig: &'static Signature, args: &[String]) -> Option<String> {
    let repeats = |arg: &String| {
        ["-type", "-name", "-iname", "-maxdepth"].contains(&arg.as_str())
            && args.iter().filter(|other| *other == arg).count() > 1
    };
    Args::unknown_option(sig, args).or_else(|| {
        args.iter()
            .enumerate()
            .find(|(at, arg)| {
                matches!(arg.as_str(), "!" | "(" | ")" | ",")
                    || repeats(arg)
                    || *at > 0 && args[at - 1] == "-type" && Kind::list(arg).is_none()
            })
            .map(|(_, arg)| arg.clone())
    })
}

fn walk_error(err: &ignore::Error) -> Option<(&Path, &std::io::Error)> {
    match err {
        ignore::Error::WithPath { path, err } => err.io_error().map(|io| (path.as_path(), io)),
        ignore::Error::WithDepth { err, .. } => walk_error(err),
        _ => None,
    }
}

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let usage =
        "find [DIR...] [-type d|f|l|p|s|b|c[,...]] [-name GLOB] [-iname GLOB] [-maxdepth N]";
    let default_root = ["."];
    let roots: &[&str] = if args.operands.is_empty() {
        &default_root
    } else {
        &args.operands
    };
    let kinds = match args.value("type") {
        None => None,
        Some(names) => Some(
            Kind::list(names)
                .ok_or_else(|| usage_error(format!("find: unknown type '{names}'"), usage))?,
        ),
    };
    let max_depth = args.number::<usize>(&SIGNATURE, "maxdepth")?;
    let names = [("name", false), ("iname", true)]
        .into_iter()
        .filter_map(|(flag, fold)| {
            let pattern = args.value(flag)?;
            Some(Pattern::compile(&[(pattern, false)]).folded(fold))
        })
        .collect();
    let filter = Filter { kinds, names };
    let mut rows = Rows::of::<FindRow>(0);
    for &label in roots {
        let (root, meta) = match metadata_operand(session, label, false) {
            Ok(pair) => pair,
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
        let root_kind = Kind::of(meta.file_type());
        if filter.accepts(root_kind, &root_name) {
            rows.push(&row(label, root_kind, meta.len()));
        }
        if root_kind != Kind::Dir {
            continue;
        }
        let mut builder = WalkBuilder::new(&root);
        builder.standard_filters(false);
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
            let Some(kind) = entry.file_type().map(Kind::of) else {
                continue;
            };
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
