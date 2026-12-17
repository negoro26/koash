use std::fs::{DirEntry, FileType, Metadata};
use std::os::unix::ffi::OsStrExt;
use std::os::unix::fs::{MetadataExt, PermissionsExt};
use std::path::Path;

use shell_kernel::Session;
use shell_value::{
    Code, Datum, FileMode, OrBlank, RecordBatch, RowOrder, Rows, UnixTime, Value, record,
};

use super::common::{kind_of, resolve_path, usage_error};
use super::fs_ops::fail_io;
use super::{lookup, sort_by, where_};
use crate::args::Args;
use crate::builtin::{Builtin, Flag, Run, Signature, builtin};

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

fn extension(name: &[u8]) -> &str {
    match name.iter().rposition(|b| *b == b'.') {
        None | Some(0) => "",
        Some(at) => std::str::from_utf8(&name[at + 1..]).unwrap_or(""),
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
    description: "List directory entries as structured records",
    flags: &[
        Flag::switch('a', "all", "include entries whose name starts with a dot"),
        Flag::switch(
            'A',
            "almost-all",
            "same as -a; `.` and `..` are never listed",
        ),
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
            "accepted; size stays a number of bytes so it can be sorted and compared",
        ),
    ],
    columns: crate::builtin::columns!["name", "ext", "kind", "size", "modified", "permissions"],
    strict_options: true,
    ..Signature::BASE
};

builtin!(Ls, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], _input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let show_all = args.has("all") || args.has("almost-all");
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
        rows: Rows::of::<LsRow>(0),
        keys: Vec::new(),
        sort,
    };
    for target in targets {
        let resolved = resolve_path(session, target);
        if std::fs::metadata(&resolved).is_ok_and(|m| m.is_dir()) {
            list_dir(session, &resolved, target, show_all, &mut listing);
            continue;
        }
        match std::fs::symlink_metadata(&resolved) {
            Ok(meta) => listing.push(target, &resolved, &meta),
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
    if args.has("reverse") {
        order = order.reverse();
    }
    batch.take_rows(order);
    Ok(Value::from_batch(batch))
}

fn name_order(batch: &RecordBatch) -> RowOrder {
    let name = batch.col_index("name").unwrap_or_default();
    batch.order_by_index(|_, row| row.get(name).as_str().unwrap_or(""))
}

fn list_dir(session: &mut Session, dir: &Path, label: &str, show_all: bool, listing: &mut Listing) {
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
        let name = file_name.to_string_lossy();
        if !show_all && name.starts_with('.') {
            continue;
        }
        match entry.metadata() {
            Ok(meta) => listing.push(&name, Path::new(&file_name), &meta),
            Err(e) => {
                fail_io(
                    session,
                    Code::Ls,
                    format!("cannot access '{label}/{name}'"),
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
    Args::parse(&SIGNATURE, args)
        .is_ok_and(|a| a.operands.len() <= 1 && a.last_of(&["t", "S"]).is_none())
}

fn digits(args: &[String]) -> bool {
    match args {
        [] => true,
        [n] => !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()) && n.parse::<usize>().is_ok(),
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

pub(crate) const STAGE_BREAK: &str = "\0";

struct Catalog {
    entries: Vec<DirEntry>,
    base: RecordBatch,
}

fn catalog(session: &Session, args: &[String]) -> Option<Catalog> {
    let args = Args::parse(&SIGNATURE, args).ok()?;
    let show_all = args.has("all") || args.has("almost-all");
    let dir = resolve_path(session, args.operands.first().copied().unwrap_or("."));
    if !std::fs::metadata(&dir).is_ok_and(|m| m.is_dir()) {
        return None;
    }
    let mut entries = Vec::new();
    let mut rows = Rows::of::<BaseRow>(0);
    for entry in std::fs::read_dir(&dir).ok()? {
        let entry = entry.ok()?;
        let file_name = entry.file_name();
        let name = file_name.to_string_lossy();
        if !show_all && name.starts_with('.') {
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
    let mut order = name_order(&base);
    if args.has("reverse") {
        order = order.reverse();
    }
    base.take_rows(order);
    Some(Catalog { entries, base })
}

fn narrow<'a>(
    session: &mut Session,
    base: RecordBatch,
    chain: &[(&'a str, &'a [String])],
) -> Option<RecordBatch> {
    let mut value = Value::from_batch(base);
    for (name, args) in chain {
        value = lookup(name)?.run(session, args, value).ok()?;
    }
    Some(value.into_batch())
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
    chain: &[(&str, &[String])],
) -> Option<Value> {
    let Catalog { entries, base } = catalog(session, args)?;
    if base.is_empty() {
        return Some(Value::from_batch(base));
    }
    entries.first()?.metadata().ok()?;
    let survivors = narrow(session, base, chain)?;
    materialize(&entries, &survivors)
}

pub(crate) struct FusedLs;

impl Builtin for FusedLs {
    fn signature(&self) -> &'static Signature {
        &SIGNATURE
    }

    fn run(&self, session: &mut Session, args: &[String], input: Value) -> Run {
        let mut parts = args.split(|a| a == STAGE_BREAK);
        let ls_args = parts.next().unwrap_or_default();
        let chain: Vec<(&str, &[String])> = parts
            .filter_map(|part| Some((part.first()?.as_str(), &part[1..])))
            .collect();
        if let Some(value) = stat_survivors_only(session, ls_args, &chain) {
            return Ok(value);
        }
        let mut value = run(session, ls_args, input)?;
        for (name, stage_args) in chain {
            let builtin =
                lookup(name).ok_or_else(|| usage_error("ls: fused stage vanished", "ls"))?;
            value = builtin.run(session, stage_args, value)?;
        }
        Ok(value)
    }
}
