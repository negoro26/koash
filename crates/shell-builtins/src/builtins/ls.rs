use std::fs::Metadata;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use globset::{Glob, GlobMatcher};
use shell_kernel::Session;
use shell_value::{
    FileMode, OrBlank, Record, Rows, StructuredDiagnostic, UnixTime, Value, column_index, record,
};

use super::common::{kind_of, resolve_path, usage_error};
use super::fs_ops::{describe, fail};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, InputMode, Placement, Signature, TxPolicy};

record! {
    struct LsRow<'a> {
        ext: &'a str,
        kind: &'a str,
        modified: OrBlank<UnixTime>,
        #[text] name: &'a str,
        permissions: FileMode,
        size: u64,
    }
}

const NAME: usize = column_index(<LsRow<'static> as Record>::COLUMNS, "name");

#[derive(Clone, Copy)]
enum SortBy {
    Name,
    Time,
    Size,
}

impl SortBy {
    fn key(self, meta: &Metadata) -> i128 {
        match self {
            Self::Name => 0,
            Self::Time => {
                -(i128::from(meta.mtime()) * 1_000_000_000 + i128::from(meta.mtime_nsec()))
            }
            Self::Size => -i128::from(meta.len()),
        }
    }
}

struct Options {
    show_all: bool,
    recurse: bool,
    max_depth: Option<usize>,
    only_files: bool,
    only_dirs: bool,
    filter: Option<GlobMatcher>,
}

impl Options {
    fn accepts(&self, base_name: &str, meta: &Metadata) -> bool {
        if self.only_files && meta.is_dir() {
            return false;
        }
        if self.only_dirs && !meta.is_dir() {
            return false;
        }
        if let Some(matcher) = &self.filter
            && !matcher.is_match(base_name)
        {
            return false;
        }
        true
    }
}

struct Listing {
    rows: Rows<LsRow<'static>>,
    keys: Vec<i128>,
    sort: SortBy,
}

impl Listing {
    fn push(&mut self, name: &str, path: &Path, meta: &Metadata) {
        self.keys.push(self.sort.key(meta));
        self.rows.push(&LsRow {
            ext: path.extension().and_then(|e| e.to_str()).unwrap_or(""),
            kind: kind_of(meta),
            modified: OrBlank(UnixTime::from_system(meta.modified())),
            name,
            permissions: FileMode(meta.permissions().mode() & 0o7777),
            size: meta.len(),
        });
    }
}

pub(super) struct Ls;

static SIGNATURE: Signature = Signature {
    name: "ls",
    aliases: &["dir", "gci"],
    description: "List directory entries as structured PowerShell-style records",
    flags: &[
        Flag::switch('a', "all", "include entries whose name starts with a dot"),
        Flag::switch(
            'A',
            "almost-all",
            "same as -a; `.` and `..` are never listed",
        ),
        Flag::long_switch("force", "include hidden entries (same as -a)"),
        Flag::switch('R', "recurse", "list subdirectories recursively"),
        Flag::long_valued("depth", "maximum recursion depth with -R/--recurse"),
        Flag::long_switch("file", "list only files"),
        Flag::long_switch("dir", "list only directories"),
        Flag::long_valued("filter", "filter entry names by glob pattern"),
        Flag::long_switch("name", "emit only entry names as plain lines"),
        Flag::short_switch(
            'l',
            "long listing; every record already carries size, time, and mode",
        ),
        Flag::short_switch('1', "one entry per line; every record is already one row"),
        Flag::short_switch('t', "newest modification time first, ties by name"),
        Flag::short_switch('S', "largest size first, ties by name"),
        Flag::switch('r', "reverse", "reverse the order"),
        Flag::switch(
            'h',
            "human-readable",
            "accepted; size stays bytes in data and formats human-readably on TTY",
        ),
    ],
    columns: crate::builtin::columns!["name", "ext", "kind", "size", "modified", "permissions"],
    input: InputMode::None,
    placement: Placement::Any,
    tx: TxPolicy::Track,
    strict_options: true,
};

impl Builtin for Ls {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(
        &self,
        session: &mut Session,
        args: &[String],
        _input: Value,
    ) -> Result<Value, StructuredDiagnostic> {
        let args = Args::parse(&SIGNATURE, args)?;
        let show_all = args.has("all") || args.has("almost-all") || args.has("force");
        let max_depth = match args.value("depth") {
            Some(raw) => Some(raw.parse::<usize>().map_err(|_| {
                usage_error(
                    format!("ls: invalid depth: '{raw}'"),
                    "ls [-aARl1tSrh] [--force] [--recurse] [--depth N] [--file] [--dir] [--filter GLOB] [--name] [PATH]...",
                )
            })?),
            None => None,
        };
        let filter = match args.value("filter") {
            Some(raw) => Some(Glob::new(raw).map(|g| g.compile_matcher()).map_err(|e| {
                usage_error(
                    format!("ls: invalid filter '{raw}': {e}"),
                    "ls [--filter GLOB] [PATH]...",
                )
            })?),
            None => None,
        };
        let opts = Options {
            show_all,
            recurse: args.has("recurse") || max_depth.is_some(),
            max_depth,
            only_files: args.has("file"),
            only_dirs: args.has("dir"),
            filter,
        };
        let targets: Vec<&str> = if args.operands.is_empty() {
            vec!["."]
        } else {
            args.operands.clone()
        };

        let sort = match args.last_of(&["t", "S"]) {
            Some("t") => SortBy::Time,
            Some("S") => SortBy::Size,
            _ => SortBy::Name,
        };
        let mut listing = Listing {
            rows: Rows::new(),
            keys: Vec::new(),
            sort,
        };
        for target in targets {
            let resolved = resolve_path(session, target);
            if std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir()) {
                session.record_read(&resolved);
                list_dir(session, &resolved, target, "", 0, &opts, &mut listing);
                continue;
            }
            match std::fs::symlink_metadata(&resolved) {
                Ok(meta) => {
                    session.record_read(&resolved);
                    let base = resolved
                        .file_name()
                        .and_then(|n| n.to_str())
                        .unwrap_or(target);
                    if opts.accepts(base, &meta) {
                        listing.push(target, &resolved, &meta);
                    }
                }
                Err(e) => {
                    fail(
                        session,
                        "E_LS",
                        format!("cannot access '{target}': {}", describe(&e)),
                    );
                }
            }
        }

        let Listing { rows, keys, .. } = listing;
        let mut batch = rows.finish_or_empty()?;
        let mut order =
            batch.order_by_index(|i, row| (keys[i], row.get(NAME).as_str().unwrap_or("")));
        if args.has("reverse") {
            order = order.reverse();
        }
        batch.take_rows(order);
        if args.has("name") {
            let mut out = Vec::new();
            batch.write_lines(&mut out);
            return Ok(Value::from_bytes(out));
        }
        Ok(Value::from_batch(batch))
    }
}

fn list_dir(
    session: &mut Session,
    dir: &Path,
    label: &str,
    prefix: &str,
    depth: usize,
    opts: &Options,
    listing: &mut Listing,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            fail(
                session,
                "E_LS",
                format!("cannot open directory '{label}': {}", describe(&e)),
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                fail(
                    session,
                    "E_LS",
                    format!("cannot read directory '{label}': {}", describe(&e)),
                );
                continue;
            }
        };
        let file_name = entry.file_name();
        let base = file_name.to_string_lossy();
        if !opts.show_all && base.starts_with('.') {
            continue;
        }
        let shown = if prefix.is_empty() {
            base.into_owned()
        } else {
            format!("{prefix}/{base}")
        };
        match entry.metadata() {
            Ok(meta) => {
                let base_str = file_name.to_string_lossy();
                if opts.accepts(&base_str, &meta) {
                    listing.push(&shown, Path::new(&file_name), &meta);
                }
                let can_descend = opts.recurse
                    && meta.is_dir()
                    && !meta.file_type().is_symlink()
                    && opts.max_depth.is_none_or(|limit| depth < limit);
                if can_descend {
                    let sub_label = format!("{label}/{base_str}");
                    list_dir(
                        session,
                        &entry.path(),
                        &sub_label,
                        &shown,
                        depth + 1,
                        opts,
                        listing,
                    );
                }
            }
            Err(e) => {
                fail(
                    session,
                    "E_LS",
                    format!("cannot access '{label}/{shown}': {}", describe(&e)),
                );
            }
        }
    }
}
