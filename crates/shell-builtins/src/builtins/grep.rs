use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;
use std::rc::Rc;

use globset::{Glob, GlobSet, GlobSetBuilder};
use grep_matcher::Matcher;
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkMatch, sinks::Bytes};
use rustc_hash::FxHashSet;
use shell_kernel::Session;
use shell_value::{
    Code, Column, Datum, Line, Record, RecordBatch, Rows, Schema, Status, StructuredDiagnostic,
    Value, record,
};

use super::common::{
    GrepPlan, HASHLINE_COLUMNS, Pattern, Window, check_killed, hashline_rows, push_hashline_line,
    resolve_path,
};
use super::fs_ops::{describe, fail, fail_io};
use super::line_matcher::LineMatcher;
use crate::args::Args;
use crate::builtin::{Flag, InputMode, Run, Signature, builtin};

record! { struct FileRow<'a> { file: &'a str } }
record! { struct CountRow<'a> { file: &'a str, count: u64 } }

const STDIN: &str = "(standard input)";

fn count_text(batch: &RecordBatch, out: &mut Vec<u8>, labeled: bool) {
    for row in batch.rows() {
        if labeled {
            out.extend_from_slice(row.get(0).as_str().unwrap_or_default().as_bytes());
            out.push(b':');
        }
        if let Datum::UInt(n) = row.get(1) {
            out.extend_from_slice(n.to_string().as_bytes());
        }
        out.push(b'\n');
    }
}

fn bare_counts(batch: &RecordBatch, out: &mut Vec<u8>) {
    count_text(batch, out, false);
}

fn labeled_counts(batch: &RecordBatch, out: &mut Vec<u8>) {
    count_text(batch, out, true);
}

pub(super) fn count_rows(labeled: bool) -> Rows {
    let form = if labeled { labeled_counts } else { bare_counts };
    Rows::new(Schema::of(CountRow::COLUMNS).with_text_form(form))
}

#[derive(Clone, Copy)]
enum Output {
    Quiet,
    Count,
    Files,
    Lines { numbered: bool },
}

enum Collect {
    Quiet,
    Lines(Rows),
    Text {
        out: Vec<u8>,
        labeled: bool,
        numbered: bool,
    },
    Files(Rows),
    Counts(Rows),
}

struct Found {
    collect: Collect,
    selected: bool,
    binary: Vec<String>,
}

impl Found {
    fn new(output: Output, labeled: bool, text: bool) -> Self {
        let collect = match output {
            Output::Quiet => Collect::Quiet,
            Output::Count => Collect::Counts(count_rows(labeled)),
            Output::Files => Collect::Files(Rows::of::<FileRow>(0)),
            Output::Lines { numbered } if text => Collect::Text {
                out: Vec::new(),
                labeled,
                numbered,
            },
            Output::Lines { .. } => Collect::Lines(hashline_rows(64)),
        };
        Self {
            collect,
            selected: false,
            binary: Vec::new(),
        }
    }

    fn count_nothing(&mut self, label: &str) {
        if let Collect::Counts(rows) = &mut self.collect {
            rows.push(&CountRow {
                file: label,
                count: 0,
            });
        }
    }

    fn done(&self) -> bool {
        matches!(self.collect, Collect::Quiet) && self.selected
    }

    fn finish(self, session: &mut Session, notices: bool) -> Run {
        let quiet = matches!(self.collect, Collect::Quiet);
        settle(session, self.selected, quiet);
        if notices {
            report_binary(session, &self.binary);
        }
        Ok(match self.collect {
            Collect::Quiet => Value::Empty,
            Collect::Text { out, .. } => Value::from_bytes(out),
            Collect::Lines(rows) | Collect::Files(rows) | Collect::Counts(rows) => {
                Value::from_batch(rows.finish())
            }
        })
    }
}

fn settle(session: &mut Session, selected: bool, quiet: bool) {
    if !selected {
        session.report_status(Status::FAILURE);
    } else if quiet {
        session.settle_status(Status::OK);
    }
}

fn report_binary(session: &mut Session, labels: &[String]) {
    for label in labels {
        session.report(StructuredDiagnostic::new(
            Code::GrepWarning,
            format!("grep: {label}: binary file matches"),
            None,
            None,
        ));
    }
}

fn has_nul(bytes: &[u8]) -> bool {
    memchr::memchr(0, &bytes[..bytes.len().min(CHUNK)]).is_some()
}

fn separate_lines(value: Value) -> Vec<u8> {
    match value {
        Value::Batch(mut batch) => {
            batch.end_lines();
            Value::from_batch(batch).into_text_bytes()
        }
        other => other.into_text_bytes(),
    }
}

fn holds_nul(batch: &RecordBatch) -> bool {
    let Some(col) = batch.schema().text_column() else {
        return false;
    };
    let mut seen = 0;
    for row in batch.rows() {
        let nul = match row.line_bytes(col) {
            Some(line) => has_nul(&line),
            None => row
                .get(col)
                .as_str()
                .is_some_and(|text| has_nul(text.as_bytes())),
        };
        seen += 1 + row.get(col).as_str().map_or(0, str::len);
        if nul {
            return true;
        }
        if seen >= CHUNK {
            return false;
        }
    }
    false
}

fn zap_nuls(bytes: &mut [u8]) {
    let mut from = 0;
    while let Some(at) = memchr::memchr(0, &bytes[from..]) {
        bytes[from + at] = b'\n';
        from += at + 1;
    }
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

struct NulMap<R> {
    inner: R,
    binary: Rc<Cell<bool>>,
}

impl<R: io::Read> io::Read for NulMap<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        let read = self.inner.read(buf)?;
        if !self.binary.get() && memchr::memchr(0, &buf[..read]).is_some() {
            self.binary.set(true);
        }
        if self.binary.get() {
            zap_nuls(&mut buf[..read]);
        }
        Ok(read)
    }
}

enum Input<'a> {
    Slice(&'a [u8]),
    Reader(Box<dyn io::Read + 'a>),
}

struct Probed<'a> {
    input: Input<'a>,
    binary: Rc<Cell<bool>>,
}

impl Probed<'_> {
    fn search(
        self,
        searcher: &mut Searcher,
        matcher: &LineMatcher,
        sink: impl FnMut(u64, &[u8]) -> io::Result<bool>,
    ) -> io::Result<()> {
        match self.input {
            Input::Slice(bytes) => searcher.search_slice(matcher, bytes, Bytes(sink)),
            Input::Reader(reader) => searcher.search_reader(matcher, reader, Bytes(sink)),
        }
    }
}

fn probe(source: Source<'_>) -> io::Result<Probed<'_>> {
    let binary = Rc::new(Cell::new(false));
    let input = match source {
        Source::Bytes(bytes) if !has_nul(bytes) => Input::Slice(bytes),
        Source::Bytes(bytes) => Input::Reader(Box::new(NulMap {
            inner: bytes,
            binary: Rc::clone(&binary),
        })),
        Source::Path(path) => {
            let mut file = File::open(path)?;
            let mut head = Vec::new();
            if file.metadata()?.is_file() {
                io::Read::read_to_end(&mut io::Read::take(&mut file, CHUNK as u64), &mut head)?;
                binary.set(has_nul(&head));
            }
            Input::Reader(Box::new(NulMap {
                inner: io::Read::chain(io::Cursor::new(head), file),
                binary: Rc::clone(&binary),
            }))
        }
    };
    Ok(Probed { input, binary })
}

fn search_target_file(
    searcher: &mut Searcher,
    matcher: &LineMatcher,
    source: Source<'_>,
    label: &str,
    found: &mut Found,
) -> io::Result<()> {
    let probed = probe(source)?;
    let binary = Rc::clone(&probed.binary);
    match &mut found.collect {
        Collect::Quiet => {
            let mut hit = false;
            let result = probed.search(searcher, matcher, |_, _| {
                hit = true;
                Ok(false)
            });
            found.selected |= hit;
            result
        }
        Collect::Counts(rows) => {
            let mut count: u64 = 0;
            let result = probed.search(searcher, matcher, |_, _| {
                count += 1;
                Ok(true)
            });
            if result.is_ok() {
                rows.push(&CountRow { file: label, count });
            }
            found.selected |= count > 0;
            result
        }
        Collect::Files(rows) => {
            let mut hit = false;
            let result = probed.search(searcher, matcher, |_, _| {
                hit = true;
                Ok(false)
            });
            if hit {
                rows.push(&FileRow { file: label });
            }
            found.selected |= hit;
            result
        }
        Collect::Lines(rows) => {
            let mut hit = false;
            let result = probed.search(searcher, matcher, |line_number, raw| {
                hit = true;
                if binary.get() {
                    return Ok(false);
                }
                push_hashline_line(rows, label, line_number, Line::new(raw).terminated());
                Ok(true)
            });
            if hit && binary.get() {
                found.binary.push(label.to_string());
            }
            found.selected |= hit;
            result
        }
        Collect::Text {
            out,
            labeled,
            numbered,
        } => {
            let mut hit = false;
            let result = probed.search(searcher, matcher, |line_number, raw| {
                hit = true;
                if binary.get() {
                    return Ok(false);
                }
                if *labeled {
                    out.extend_from_slice(label.as_bytes());
                    out.push(b':');
                }
                if *numbered {
                    out.extend_from_slice(line_number.to_string().as_bytes());
                    out.push(b':');
                }
                out.extend_from_slice(raw);
                if !raw.ends_with(b"\n") {
                    out.push(b'\n');
                }
                Ok(true)
            });
            if hit && binary.get() {
                found.binary.push(label.to_string());
            }
            found.selected |= hit;
            result
        }
    }
}

static SIGNATURE: Signature = Signature {
    name: "grep",
    description: "Search files or input stream with Hashline anchors",
    flags: &[
        Flag::switch('i', "ignore-case", "case-insensitive match"),
        Flag::switch(
            'n',
            "line-number",
            "number input rows that carry no line column",
        ),
        Flag::switch(
            'r',
            "recursive",
            "search directory operands, or the current directory",
        ),
        Flag::short_switch('R', "same as -r, and follow symbolic links"),
        Flag::switch(
            'E',
            "extended-regexp",
            "interpret the pattern as an extended regular expression",
        ),
        Flag::switch(
            'G',
            "basic-regexp",
            "interpret the pattern as a basic regular expression (the default)",
        ),
        Flag::switch(
            'P',
            "perl-regexp",
            "interpret the pattern as a Perl-style regular expression",
        ),
        Flag::switch('F', "fixed-strings", "match the pattern as plain text"),
        Flag::switch('w', "word-regexp", "match whole words only"),
        Flag::switch('v', "invert-match", "select lines that do not match"),
        Flag::switch(
            'l',
            "files-with-matches",
            "print only the names of files that match",
        ),
        Flag::switch('c', "count", "print a match count per file"),
        Flag::switch('q', "quiet", "suppress normal output; exit status only"),
        Flag::long_switch("silent", "same as -q"),
        Flag::switch(
            'H',
            "with-filename",
            "prefix each count with its file name, even for one file",
        ),
        Flag::switch(
            's',
            "no-messages",
            "do not report unreadable or missing operands",
        ),
        Flag::long_valued("include", "search only files whose name matches the glob"),
        Flag::long_valued("exclude", "skip files whose name matches the glob"),
    ],
    columns: HASHLINE_COLUMNS,
    input: InputMode::Lines,
    strict_options: true,
    write_error: Status::USAGE,
    ..Signature::BASE
};

builtin!(Grep, &SIGNATURE, run, reads_input = reads_input);

fn grep_error(mut diag: StructuredDiagnostic) -> StructuredDiagnostic {
    diag.code = Code::Grep;
    diag
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let opts = parse_grep_opts(args)?;
    let matcher = opts.pattern.matcher().map_err(grep_error)?;
    let mut searcher = SearcherBuilder::new()
        .invert_match(opts.invert)
        .bom_sniffing(false)
        .build();
    if opts.paths.is_empty() && !opts.recursive {
        let bytes = match input {
            Value::Batch(batch) if batch.schema().text_form().is_none() && !holds_nul(&batch) => {
                return grep_table(session, &opts, &matcher, batch);
            }
            other => separate_lines(other),
        };
        let mut found = Found::new(opts.output, opts.with_filename, session.fds.wants_text());
        let searched = search_target_file(
            &mut searcher,
            &matcher,
            Source::Bytes(&bytes),
            STDIN,
            &mut found,
        );
        if let Err(e) = searched {
            unreadable(session, &opts, STDIN, &e);
        }
        return found.finish(session, !opts.no_messages);
    }
    let operands: Vec<&str> = if opts.paths.is_empty() {
        vec![""]
    } else {
        opts.paths.iter().map(String::as_str).collect()
    };
    let labeled = opts.with_filename
        || operands.len() > 1
        || (opts.recursive
            && operands
                .first()
                .is_some_and(|op| op.is_empty() || resolve_path(session, op).is_dir()));
    let mut found = Found::new(opts.output, labeled, session.fds.wants_text());
    let mut stdin = Some(input);
    let mut visit = |session: &mut Session, target: Target<'_>, label: &str| {
        let searched = match target {
            Target::File(path) => {
                session.record_read(path);
                search_target_file(
                    &mut searcher,
                    &matcher,
                    Source::Path(path),
                    label,
                    &mut found,
                )
            }
            Target::Stdin => {
                let bytes = stdin.take().map(separate_lines).unwrap_or_default();
                search_target_file(
                    &mut searcher,
                    &matcher,
                    Source::Bytes(&bytes),
                    label,
                    &mut found,
                )
            }
            Target::Directory => {
                found.count_nothing(label);
                Err(io::Error::from_raw_os_error(nix::libc::EISDIR))
            }
        };
        if let Err(e) = searched {
            unreadable(session, &opts, label, &e);
        }
        !found.done()
    };
    for operand in operands {
        check_killed(session)?;
        if operand == "-" {
            if !visit(session, Target::Stdin, STDIN) {
                break;
            }
            continue;
        }
        let target = if operand.is_empty() {
            session.cwd.clone()
        } else {
            resolve_path(session, operand)
        };
        match std::fs::metadata(&target) {
            Err(e) => unreadable(session, &opts, operand, &e),
            Ok(meta) if meta.is_dir() && opts.recursive => {
                let mut chain = Vec::new();
                let walked = walk(session, &opts, &target, operand, &mut chain, &mut visit)?;
                if !walked {
                    break;
                }
            }
            Ok(meta) if meta.is_dir() => {
                if !visit(session, Target::Directory, operand) {
                    break;
                }
            }
            Ok(_) => {
                if opts.admits(&target) && !visit(session, Target::File(&target), operand) {
                    break;
                }
            }
        }
    }
    found.finish(session, !opts.no_messages)
}

enum Target<'a> {
    Stdin,
    File(&'a Path),
    Directory,
}

type Visit<'a> = dyn FnMut(&mut Session, Target<'_>, &str) -> bool + 'a;

fn join_label(label: &str, name: &str) -> String {
    if label.is_empty() {
        name.to_string()
    } else if label.ends_with('/') {
        format!("{label}{name}")
    } else {
        format!("{label}/{name}")
    }
}

fn walk(
    session: &mut Session,
    opts: &GrepOpts,
    dir: &Path,
    label: &str,
    chain: &mut Vec<(u64, u64)>,
    visit: &mut Visit<'_>,
) -> Result<bool, StructuredDiagnostic> {
    use std::os::unix::fs::MetadataExt;
    check_killed(session)?;
    if let Ok(meta) = std::fs::metadata(dir) {
        let id = (meta.dev(), meta.ino());
        if chain.contains(&id) {
            return Ok(true);
        }
        chain.push(id);
    }
    let names = match std::fs::read_dir(dir) {
        Ok(entries) => {
            let mut names: Vec<_> = entries
                .filter_map(Result::ok)
                .map(|e| e.file_name())
                .collect();
            names.sort();
            names
        }
        Err(e) => {
            unreadable(session, opts, label, &e);
            chain.pop();
            return Ok(true);
        }
    };
    let mut more = true;
    for name in names {
        let path = dir.join(&name);
        let child = join_label(label, &name.to_string_lossy());
        let meta = if opts.follow {
            std::fs::metadata(&path)
        } else {
            std::fs::symlink_metadata(&path)
        };
        more = match meta {
            Err(e) => {
                unreadable(session, opts, &child, &e);
                true
            }
            Ok(meta) if meta.is_dir() => walk(session, opts, &path, &child, chain, visit)?,
            Ok(meta) if meta.is_file() && opts.admits(&path) => {
                visit(session, Target::File(&path), &child)
            }
            Ok(_) => true,
        };
        if !more {
            break;
        }
    }
    chain.pop();
    Ok(more)
}

fn unreadable(session: &mut Session, opts: &GrepOpts, label: &str, err: &io::Error) {
    if opts.no_messages {
        session.report_status(Status::USAGE);
    } else {
        fail(
            session,
            Code::Grep,
            format!("grep: {label}: {}", describe(err)),
        );
    }
}

fn reads_input(args: &[String]) -> bool {
    parse_grep_opts(args).map_or(true, |o| {
        (o.paths.is_empty() && !o.recursive) || o.paths.iter().any(|p| p == "-")
    })
}

struct GrepOpts {
    pattern: Pattern,
    invert: bool,
    output: Output,
    recursive: bool,
    follow: bool,
    with_filename: bool,
    no_messages: bool,
    includes: Option<GlobSet>,
    excludes: Option<GlobSet>,
    paths: Vec<String>,
}

impl GrepOpts {
    fn admits(&self, path: &Path) -> bool {
        let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
        if let Some(inc) = &self.includes
            && !inc.is_match(path)
            && !inc.is_match(fname)
        {
            return false;
        }
        if let Some(exc) = &self.excludes
            && (exc.is_match(path) || exc.is_match(fname))
        {
            return false;
        }
        true
    }
}

fn build_globset(patterns: &[String]) -> Result<Option<GlobSet>, StructuredDiagnostic> {
    if patterns.is_empty() {
        return Ok(None);
    }
    let glob_error =
        |e: globset::Error| StructuredDiagnostic::new(Code::Glob, e.to_string(), None, None);
    let mut builder = GlobSetBuilder::new();
    for pat in patterns {
        builder.add(Glob::new(pat).map_err(glob_error)?);
    }
    Ok(Some(builder.build().map_err(glob_error)?))
}

fn parse_grep_opts(args: &[String]) -> Result<GrepOpts, StructuredDiagnostic> {
    let args = Args::parse(&SIGNATURE, args)?;
    let globs = |key: &str| args.values(key).map(str::to_string).collect::<Vec<_>>();
    let includes = build_globset(&globs("include"))?;
    let excludes = build_globset(&globs("exclude"))?;
    let Some((text, paths)) = args.operands.split_first() else {
        return Err(StructuredDiagnostic::new(
            Code::Args,
            "grep requires a search pattern",
            None,
            Some("usage: grep [-iqrnFwvlc] [--include <glob>] <pattern> [path...]".to_string()),
        ));
    };
    let output = if args.has("quiet") || args.has("silent") {
        Output::Quiet
    } else if args.has("files-with-matches") {
        Output::Files
    } else if args.has("count") {
        Output::Count
    } else {
        Output::Lines {
            numbered: args.has("line-number"),
        }
    };
    Ok(GrepOpts {
        pattern: Pattern {
            text: (*text).to_string(),
            ignore_case: args.has("ignore-case"),
            fixed: args.has("fixed-strings"),
            extended: args.last_of(&["E", "G", "P"]).is_some_and(|f| f != "G"),
            word: args.has("word-regexp"),
        },
        invert: args.has("invert-match"),
        output,
        recursive: args.has("recursive") || args.has("R"),
        follow: args.has("R"),
        with_filename: args.has("with-filename"),
        no_messages: args.has("no-messages"),
        includes,
        excludes,
        paths: paths.iter().map(|&s| s.to_string()).collect(),
    })
}

fn grep_table(
    session: &mut Session,
    opts: &GrepOpts,
    matcher: &LineMatcher,
    mut batch: RecordBatch,
) -> Result<Value, StructuredDiagnostic> {
    let cols = batch
        .schema()
        .text_column()
        .or_else(|| batch.col_index("text"))
        .map_or(0..batch.ncols(), |col| col..col + 1);
    let numbered = matches!(opts.output, Output::Lines { numbered: true });
    let mut line = Vec::new();
    let mut scratch = String::new();
    let mut seen = 0u64;
    let mut numbers = Vec::new();
    batch.retain_rows(|row| {
        seen += 1;
        let exact = (cols.len() == 1)
            .then(|| row.line_bytes(cols.start))
            .flatten();
        let bytes = match (&exact, cols.len(), row.get(cols.start)) {
            (Some(exact), ..) => exact.as_ref(),
            (None, 1, Datum::Str(text)) => text.as_bytes(),
            _ => {
                line.clear();
                row.write_line(cols.clone(), &mut line, &mut scratch);
                &line
            }
        };
        let kept = matcher.is_match(bytes).is_ok_and(|hit| hit) != opts.invert;
        if kept && numbered {
            numbers.push(seen);
        }
        kept
    });
    let selected = batch.nrows() > 0;
    settle(session, selected, matches!(opts.output, Output::Quiet));
    match opts.output {
        Output::Quiet => Ok(Value::Empty),
        Output::Count => {
            let mut counts = count_rows(opts.with_filename);
            counts.push(&CountRow {
                file: STDIN,
                count: batch.nrows() as u64,
            });
            Ok(Value::from_batch(counts.finish()))
        }
        Output::Files => {
            let file_col = batch.col_index("file");
            let mut files = Rows::of::<FileRow>(0);
            let mut named = FxHashSet::default();
            for row in batch.rows() {
                let file = file_col.and_then(|col| row.get(col).as_str());
                if named.insert(file) {
                    files.push(&FileRow {
                        file: file.unwrap_or(STDIN),
                    });
                }
            }
            Ok(Value::from_batch(files.finish()))
        }
        Output::Lines { .. } if numbered && batch.col_index("line").is_none() => {
            let mut columns = vec![Column::new("line")];
            columns.extend(batch.schema().columns().iter().cloned());
            let mut rows = Rows::new(Schema::from(columns));
            for (row, number) in batch.rows().zip(numbers) {
                rows.push_with(|out| {
                    out.put(Datum::UInt(number));
                    for cell in row.iter() {
                        out.put(cell);
                    }
                });
            }
            Ok(Value::from_batch(rows.finish()))
        }
        Output::Lines { .. } => {
            batch.end_lines();
            Ok(Value::from_batch(batch))
        }
    }
}

const CHUNK: usize = 256 * 1024;

struct Keep {
    window: Window,
    offered: bool,
    binary: bool,
    seen: u64,
    kept: u64,
    rows: Rows,
    ring: VecDeque<(usize, u64, Vec<u8>)>,
}

impl Keep {
    fn full(&self) -> bool {
        match self.window {
            Window::First(n) => self.kept >= n,
            Window::Last(n) => n == 0,
            Window::From(_) => false,
        }
    }

    fn found_binary(&mut self) -> bool {
        self.offered = true;
        self.binary = true;
        false
    }

    fn offer(&mut self, files: &[&str], file: usize, line: u64, raw: &[u8]) -> bool {
        self.offered = true;
        match self.window {
            Window::First(_) => {
                push_hashline_line(
                    &mut self.rows,
                    files[file],
                    line,
                    Line::new(raw).terminated(),
                );
                self.kept += 1;
            }
            Window::Last(n) => {
                if self.ring.len() as u64 == n {
                    self.ring.pop_front();
                }
                self.ring.push_back((file, line, raw.to_vec()));
            }
            Window::From(from) => {
                self.seen += 1;
                if self.seen >= from {
                    push_hashline_line(
                        &mut self.rows,
                        files[file],
                        line,
                        Line::new(raw).terminated(),
                    );
                }
            }
        }
        !self.full()
    }

    fn finish(mut self, files: &[&str]) -> RecordBatch {
        for (file, line, raw) in self.ring {
            push_hashline_line(
                &mut self.rows,
                files[file],
                line,
                Line::new(&raw).terminated(),
            );
        }
        self.rows.finish()
    }
}

type Each<'a> = &'a mut dyn FnMut(u64, &[u8], bool) -> bool;

struct Lines<'a> {
    base: u64,
    binary: bool,
    each: Each<'a>,
}

impl Sink for Lines<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> Result<bool, io::Error> {
        let line = self.base + found.line_number().unwrap_or(0);
        Ok((self.each)(line, found.bytes(), self.binary))
    }
}

fn newlines(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|&&b| b == b'\n').count() as u64
}

fn read_fill(file: &mut File, buf: &mut [u8]) -> io::Result<usize> {
    let mut filled = 0;
    while filled < buf.len() {
        match io::Read::read(file, &mut buf[filled..]) {
            Ok(0) => break,
            Ok(n) => filled += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
            Err(e) => return Err(e),
        }
    }
    Ok(filled)
}

struct Scan<'a> {
    matcher: &'a LineMatcher,
    searcher: Searcher,
    numbered: bool,
    binary: bool,
    buf: Vec<u8>,
}

impl Scan<'_> {
    fn file(&mut self, file: &mut File, each: Each<'_>) -> io::Result<()> {
        let mut filled = 0;
        let mut base = 0;
        loop {
            let read = read_fill(file, &mut self.buf[filled..])?;
            let eof = read < self.buf.len() - filled;
            filled += read;
            let end = if eof {
                filled
            } else if let Some(at) = memchr::memrchr(b'\n', &self.buf[..filled]) {
                at + 1
            } else {
                self.buf.resize(self.buf.len() * 2, 0);
                continue;
            };
            if !self.chunk(end, base, each) {
                return Ok(());
            }
            if eof {
                return Ok(());
            }
            if self.numbered {
                base += newlines(&self.buf[..end]);
            }
            self.buf.copy_within(end..filled, 0);
            filled -= end;
        }
    }

    fn chunk(&mut self, end: usize, base: u64, each: Each<'_>) -> bool {
        if !self.binary && has_nul(&self.buf[..end]) {
            self.binary = true;
        }
        if self.binary {
            zap_nuls(&mut self.buf[..end]);
        }
        let binary = self.binary;
        let mut stopped = false;
        let mut watch = |line: u64, raw: &[u8], binary: bool| {
            let go = each(line, raw, binary);
            stopped = !go;
            go
        };
        let sink = Lines {
            base,
            binary,
            each: &mut watch,
        };
        let _ = self
            .searcher
            .search_slice(self.matcher, &self.buf[..end], sink);
        !stopped
    }
}

const PROBED_FILES: usize = 64;

type Handles = Vec<Option<io::Result<File>>>;

fn probe_heads(session: &Session, files: &[&str]) -> (bool, Handles) {
    let mut room = CHUNK as u64;
    let mut head = Vec::new();
    let mut handles: Handles = Vec::new();
    for operand in files.iter().take(PROBED_FILES) {
        let path = resolve_path(session, operand);
        if room == 0 || !std::fs::metadata(&path).is_ok_and(|meta| meta.is_file()) {
            handles.push(None);
            continue;
        }
        let mut file = match File::open(&path) {
            Ok(file) => file,
            Err(e) => {
                handles.push(Some(Err(e)));
                continue;
            }
        };
        head.clear();
        let ready = io::Read::read_to_end(&mut io::Read::take(&mut file, room), &mut head)
            .and_then(|_| io::Seek::seek(&mut file, io::SeekFrom::Start(0)));
        if let Err(e) = ready {
            handles.push(Some(Err(e)));
            continue;
        }
        handles.push(Some(Ok(file)));
        if has_nul(&head) {
            return (true, handles);
        }
        room = room.saturating_sub(head.len() as u64);
    }
    (false, handles)
}

pub(super) fn grep_files(session: &mut Session, files: &[&str], plan: &GrepPlan) -> Run {
    let matcher = plan.pattern.matcher()?;
    let (binary, mut probed) = probe_heads(session, files);
    let mut scan = Scan {
        matcher: &matcher,
        searcher: SearcherBuilder::new()
            .invert_match(plan.invert)
            .line_number(!plan.count)
            .bom_sniffing(false)
            .build(),
        numbered: !plan.count,
        binary,
        buf: vec![0; CHUNK],
    };
    let mut keep = Keep {
        window: plan.window,
        offered: false,
        binary: false,
        seen: 0,
        kept: 0,
        rows: hashline_rows(0),
        ring: VecDeque::new(),
    };
    let mut total = 0u64;
    for (index, &operand) in files.iter().enumerate() {
        let path = resolve_path(session, operand);
        let opened = probed
            .get_mut(index)
            .and_then(Option::take)
            .unwrap_or_else(|| File::open(&path));
        if opened.is_ok() {
            session.record_read(&path);
        }
        let result = if plan.count || !keep.full() {
            opened.and_then(|mut file| {
                if plan.count {
                    scan.file(&mut file, &mut |_, _, _| {
                        total += 1;
                        true
                    })
                } else {
                    scan.file(&mut file, &mut |line, text, binary| {
                        if binary {
                            keep.found_binary()
                        } else {
                            keep.offer(files, index, line, text)
                        }
                    })
                }
            })
        } else {
            opened.and_then(|mut file| io::Read::read(&mut file, &mut [0u8; 1]).map(drop))
        };
        if let Err(e) = result {
            fail_io(session, Code::Cat, format!("cat: {operand}"), &e);
        }
    }
    if keep.binary {
        report_binary(session, &[STDIN.to_string()]);
    }
    let selected = if plan.count { total > 0 } else { keep.offered };
    if !selected {
        session.report_downstream_status(Status::FAILURE);
    }
    if plan.count {
        let mut counts = count_rows(false);
        counts.push(&CountRow {
            file: STDIN,
            count: total,
        });
        return Ok(Value::from_batch(counts.finish()));
    }
    Ok(Value::from_batch(keep.finish(files)))
}
