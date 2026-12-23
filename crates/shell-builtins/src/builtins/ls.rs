use std::fs::{DirEntry, FileType, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use globset::{Glob, GlobMatcher};
use shell_core::Session;
use shell_core::value::{
    Code, Datum, FileMode, OrBlank, Record, RecordBatch, RowOrder, Rows, Status,
    StructuredDiagnostic, UnixTime, Value, record,
};

use super::common::{all_digits, kind_of, resolve_path, usage_error};
use super::fs_ops::fail_io;
use super::{sort_by, where_};
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Builtin, Flag, Run, Signature};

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

record! {
    struct BaseRow<'a> {
        ext: &'a str,
        kind: &'a str,
        #[text] name: &'a str,
        entry: u64,
    }
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum SortBy {
    Name,
    Time,
    Size,
}

impl SortBy {
    fn of(args: &Args<'_>) -> Self {
        match args.last_of(&["t", "S"]) {
            Some("t") => Self::Time,
            Some("S") => Self::Size,
            _ => Self::Name,
        }
    }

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

fn extension(name: &[u8]) -> &str {
    match name.iter().rposition(|b| *b == b'.') {
        None | Some(0) => "",
        Some(at) => std::str::from_utf8(&name[at + 1..]).unwrap_or(""),
    }
}

struct Options {
    show_all: bool,
    sort: SortBy,
    reverse: bool,
    recurse: bool,
    max_depth: Option<usize>,
    only_files: bool,
    only_dirs: bool,
    filter: Option<GlobMatcher>,
}

impl Options {
    fn parse(args: &Args<'_>) -> Result<Self, StructuredDiagnostic> {
        let usage = "ls [-aARl1tSrh] [--force] [--recurse] [--depth N] [--file] [--dir] [--filter GLOB] [--name] [PATH]...";
        let max_depth = args
            .value("depth")
            .map(|raw| {
                raw.parse::<usize>()
                    .map_err(|_| usage_error(format!("ls: invalid depth: '{raw}'"), usage))
            })
            .transpose()?;
        let filter = args
            .value("filter")
            .map(|raw| {
                Glob::new(raw)
                    .map(|glob| glob.compile_matcher())
                    .map_err(|e| usage_error(format!("ls: invalid filter '{raw}': {e}"), usage))
            })
            .transpose()?;
        Ok(Self {
            show_all: args.has("all") || args.has("almost-all") || args.has("force"),
            sort: SortBy::of(args),
            reverse: args.has("reverse"),
            recurse: args.has("recurse") || max_depth.is_some(),
            max_depth,
            only_files: args.has("file"),
            only_dirs: args.has("dir"),
            filter,
        })
    }

    fn accepts(&self, base_name: &str, meta: &Metadata) -> bool {
        (!self.only_files || !meta.is_dir())
            && (!self.only_dirs || meta.is_dir())
            && self.filter.as_ref().is_none_or(|m| m.is_match(base_name))
    }
}

struct Listing {
    rows: Rows,
    keys: Vec<i128>,
    sort: SortBy,
}

impl Listing {
    fn push(&mut self, name: &str, path: &Path, meta: &Metadata) {
        self.keys.push(self.sort.key(meta));
        self.rows.push(&LsRow {
            ext: path
                .file_name()
                .map(|n| extension(n.as_bytes()))
                .unwrap_or(""),
            kind: kind_of(meta),
            modified: OrBlank(UnixTime::from_system(meta.modified())),
            name,
            permissions: FileMode(meta.permissions().mode() & 0o7777),
            size: meta.len(),
        });
    }
}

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
            "long listing; as text, what GNU ls -l prints; a table always has size, time and mode",
        ),
        Flag::short_switch('1', "one entry per line; every record is already one row"),
        Flag::short_switch('t', "newest modification time first, ties by name"),
        Flag::short_switch('S', "largest size first, ties by name"),
        Flag::switch('r', "reverse", "reverse the order"),
        Flag::switch(
            'h',
            "human-readable",
            "accepted; size stays bytes in data and formats human-readably in tables",
        ),
    ],
    columns: <LsRow<'static> as Record>::COLUMNS,
    strict_options: true,
    write_error: Status::USAGE,
    ..Signature::BASE
};

builtin!(Ls, &SIGNATURE, run, system_text = system_text);

const GNU_LONG_OPTIONS: [&str; 4] = ["--all", "--almost-all", "--reverse", "--human-readable"];

fn system_text(args: &[String]) -> bool {
    Args::parse(&SIGNATURE, args)
        .is_ok_and(|args| args.has("l") || args.has("recurse") || args.operands.len() > 1)
        && args
            .iter()
            .all(|arg| !arg.starts_with("--") || GNU_LONG_OPTIONS.contains(&arg.as_str()))
}

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let opts = Options::parse(&args)?;
    let targets: Vec<&str> = if args.operands.is_empty() {
        vec!["."]
    } else {
        args.operands.clone()
    };
    let plain_names = (session.fds.wants_text() || args.has("name"))
        && opts.sort == SortBy::Name
        && !opts.only_files
        && !opts.only_dirs
        && !opts.recurse;
    if plain_names && let Some(lines) = try_plain_names(session, &targets, &opts) {
        return Ok(Value::from_bytes(lines));
    }
    let mut listing = Listing {
        rows: Rows::of::<LsRow>(0),
        keys: Vec::new(),
        sort: opts.sort,
    };
    for target in targets {
        let resolved = resolve_path(session, target);
        match std::fs::symlink_metadata(&resolved) {
            Ok(meta)
                if meta.is_dir()
                    || (meta.is_symlink()
                        && std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir())) =>
            {
                session.record_read(&resolved);
                list_dir(session, &resolved, (target, ""), 0, &opts, &mut listing);
            }
            Ok(meta) => {
                session.record_read(&resolved);
                let base = resolved.file_name().and_then(|n| n.to_str());
                if opts.accepts(base.unwrap_or(target), &meta) {
                    listing.push(target, &resolved, &meta);
                }
            }
            Err(e) => {
                fail_io(session, Code::Ls, format!("cannot access '{target}'"), &e);
            }
        }
    }
    let Listing { rows, keys, sort } = listing;
    let mut batch = rows.finish_or_empty();
    let name = batch.col_index("name").unwrap_or_default();
    let mut order = match sort {
        SortBy::Name => name_order(&batch),
        _ => batch.order_by_index(|i, row| (keys[i], row.get(name).as_str().unwrap_or(""))),
    };
    if opts.reverse {
        order = order.reverse();
    }
    batch.take_rows(order);
    if args.has("name") {
        let mut lines = Vec::new();
        batch.write_lines(&mut lines);
        return Ok(Value::from_bytes(lines));
    }
    Ok(Value::from_batch(batch))
}

fn list_dir_names(dir: &Path, opts: &Options, names: &mut Vec<String>) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return false;
    };
    let mut probed = false;
    for entry in entries {
        let Ok(entry) = entry else {
            return false;
        };
        let file_name = entry.file_name();
        if !opts.show_all && file_name.as_bytes().first() == Some(&b'.') {
            continue;
        }
        if !probed {
            probed = true;
            if entry.metadata().is_err() {
                return false;
            }
        }
        let name = match file_name.into_string() {
            Ok(s) => s,
            Err(os) => os.to_string_lossy().into_owned(),
        };
        if opts.filter.as_ref().is_some_and(|m| !m.is_match(&name)) {
            continue;
        }
        names.push(name);
    }
    true
}

fn try_plain_names(session: &mut Session, targets: &[&str], opts: &Options) -> Option<Vec<u8>> {
    let mut names = Vec::new();
    let mut read_paths = Vec::new();
    for &target in targets {
        let resolved = resolve_path(session, target);
        let meta = std::fs::symlink_metadata(&resolved).ok()?;
        let is_dir = meta.is_dir()
            || (meta.is_symlink() && std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir()));
        if is_dir {
            if !list_dir_names(&resolved, opts, &mut names) {
                return None;
            }
            read_paths.push(resolved);
        } else {
            let base = resolved.file_name().and_then(|n| n.to_str());
            if opts
                .filter
                .as_ref()
                .is_none_or(|m| m.is_match(base.unwrap_or(target)))
            {
                names.push(target.to_string());
            }
            read_paths.push(resolved);
        }
    }
    for path in read_paths {
        session.record_read(&path);
    }
    names.sort_unstable();
    if opts.reverse {
        names.reverse();
    }
    let total = names.iter().map(|n| n.len() + 1).sum();
    let mut out = Vec::with_capacity(total);
    for name in names {
        out.extend_from_slice(name.as_bytes());
        out.push(b'\n');
    }
    Some(out)
}

fn name_order(batch: &RecordBatch) -> RowOrder {
    let name = batch.col_index("name").unwrap_or_default();
    batch.order_by_index(|_, row| row.get(name).as_str().unwrap_or(""))
}

fn list_dir(
    session: &mut Session,
    dir: &Path,
    (label, prefix): (&str, &str),
    depth: usize,
    opts: &Options,
    listing: &mut Listing,
) {
    let entries = match std::fs::read_dir(dir) {
        Ok(entries) => entries,
        Err(e) => {
            fail_io(
                session,
                Code::Ls,
                format!("cannot open directory '{label}'"),
                &e,
            );
            return;
        }
    };
    for entry in entries {
        let entry = match entry {
            Ok(entry) => entry,
            Err(e) => {
                fail_io(
                    session,
                    Code::Ls,
                    format!("cannot read directory '{label}'"),
                    &e,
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
            base.to_string()
        } else {
            format!("{prefix}/{base}")
        };
        match entry.metadata() {
            Ok(meta) => {
                if opts.accepts(&base, &meta) {
                    listing.push(&shown, Path::new(&file_name), &meta);
                }
                if opts.recurse && meta.is_dir() && opts.max_depth.is_none_or(|limit| depth < limit)
                {
                    let sub_label = format!("{label}/{base}");
                    let sub = (sub_label.as_str(), shown.as_str());
                    list_dir(session, &entry.path(), sub, depth + 1, opts, listing);
                }
            }
            Err(e) => {
                fail_io(
                    session,
                    Code::Ls,
                    format!("cannot access '{label}/{shown}'"),
                    &e,
                );
            }
        }
    }
}

const BASE_COLUMNS: [&str; 3] = ["name", "ext", "kind"];

fn kind_name(file_type: FileType) -> &'static str {
    if file_type.is_dir() {
        "dir"
    } else if file_type.is_symlink() {
        "symlink"
    } else {
        "file"
    }
}

pub(crate) fn fuses_args(args: &[String]) -> bool {
    const PLAIN_LISTING: [&str; 6] = ["recurse", "depth", "file", "dir", "filter", "name"];
    Args::parse(&SIGNATURE, args).is_ok_and(|a| {
        a.operands.len() <= 1
            && SortBy::of(&a) == SortBy::Name
            && !PLAIN_LISTING.iter().any(|flag| a.has(flag))
    })
}

fn digits(args: &[String]) -> bool {
    match args {
        [] => true,
        [n] => all_digits(n) && n.parse::<usize>().is_ok(),
        _ => false,
    }
}

pub(crate) fn fuses_stage(name: &str, args: &[String]) -> bool {
    match name {
        "where" => where_::reads_only(args, &BASE_COLUMNS),
        "sort-by" => sort_by::sorts_only(args, &BASE_COLUMNS),
        "first" | "last" | "skip" => digits(args),
        _ => false,
    }
}

pub(crate) fn narrows(name: &str) -> bool {
    matches!(name, "where" | "first" | "last" | "skip")
}

pub(crate) struct LsPlan {
    pub chain: Vec<(&'static dyn Builtin, Vec<String>)>,
}

struct Catalog {
    entries: Vec<DirEntry>,
    base: RecordBatch,
}

fn sorts_by_name_before_window(plan: &LsPlan) -> bool {
    for (builtin, args) in &plan.chain {
        match builtin.signature().name {
            "sort-by" => return sort_by::sorts_only(args, &["name"]),
            "first" | "last" | "skip" => return false,
            _ => {}
        }
    }
    false
}

fn catalog(session: &mut Session, args: &[String], skip_sort: bool) -> Option<Catalog> {
    let args = Args::parse(&SIGNATURE, args).ok()?;
    let opts = Options::parse(&args).ok()?;
    let dir = resolve_path(session, args.operands.first().copied().unwrap_or("."));
    if !std::fs::metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    session.record_read(&dir);
    let mut entries = Vec::new();
    let mut rows = Rows::of::<BaseRow>(0);
    for entry in std::fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !opts.show_all && name.starts_with('.') {
            continue;
        }
        rows.push(&BaseRow {
            ext: extension(file_name.as_bytes()),
            kind: kind_name(entry.file_type().ok()?),
            name: &name,
            entry: entries.len() as u64,
        });
        entries.push(entry);
    }
    let mut base = rows.finish_or_empty();
    if !skip_sort {
        let mut order = name_order(&base);
        if opts.reverse {
            order = order.reverse();
        }
        base.take_rows(order);
    }
    Some(Catalog { entries, base })
}

fn narrow(
    session: &mut Session,
    base: RecordBatch,
    plan: &LsPlan,
) -> Result<RecordBatch, StructuredDiagnostic> {
    let mut value = Value::from_batch(base);
    for (builtin, args) in &plan.chain {
        value = builtin.run(session, args, value)?;
    }
    Ok(value.into_batch())
}

fn materialize(entries: &[DirEntry], survivors: &RecordBatch) -> Option<Value> {
    let entry = survivors.col_index("entry")?;
    let mut listing = Listing {
        rows: Rows::of::<LsRow>(survivors.nrows()),
        keys: Vec::new(),
        sort: SortBy::Name,
    };
    for row in survivors.rows() {
        let Datum::UInt(at) = row.get(entry) else {
            return None;
        };
        let source = entries.get(usize::try_from(at).ok()?)?;
        let file_name = source.file_name();
        listing.push(
            &file_name.to_string_lossy(),
            Path::new(&file_name),
            &source.metadata().ok()?,
        );
    }
    Some(Value::from_batch(listing.rows.finish()))
}

fn stat_survivors_only(
    session: &mut Session,
    args: &[String],
    plan: &LsPlan,
) -> Result<Option<Value>, StructuredDiagnostic> {
    let Some(Catalog { entries, base }) = catalog(session, args, sorts_by_name_before_window(plan))
    else {
        return Ok(None);
    };
    if base.is_empty() {
        return Ok(Some(Value::from_batch(base)));
    }
    if entries.first().and_then(|e| e.metadata().ok()).is_none() {
        return Ok(None);
    }
    let survivors = narrow(session, base, plan)?;
    Ok(materialize(&entries, &survivors))
}

pub(crate) fn run_fused(
    session: &mut Session,
    args: &[String],
    plan: &LsPlan,
    input: Value,
) -> Run {
    if let Some(value) = stat_survivors_only(session, args, plan)? {
        return Ok(value);
    }
    let mut value = run(session, args, input)?;
    for (builtin, stage_args) in &plan.chain {
        value = builtin.run(session, stage_args, value)?;
    }
    Ok(value)
}
