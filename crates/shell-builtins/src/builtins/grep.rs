use std::collections::VecDeque;
use std::io;
use std::path::Path;

use globset::{Glob, GlobSet, GlobSetBuilder};
use grep_matcher::Matcher;
use grep_regex::RegexMatcher;
use grep_searcher::{Searcher, SearcherBuilder, Sink, SinkMatch, sinks::UTF8};
use ignore::WalkBuilder;
use rustc_hash::FxHashSet;
use shell_kernel::Session;
use shell_value::{
    Code, Column, Datum, RecordBatch, Rows, Schema, Status, StructuredDiagnostic, Value, record,
};

use super::common::{
    GrepPlan, HASHLINE_COLUMNS, Window, check_killed, grep_matcher, hashline_rows,
    push_hashline_row, resolve_path,
};
use super::fs_ops::{describe, fail, fail_io};
use crate::args::Args;
use crate::builtin::{Flag, InputMode, Run, Signature, builtin};

record! { struct FileRow<'a> { file: &'a str } }
record! { struct CountRow<'a> { file: &'a str, count: u64 } }

enum Found {
    Lines(Rows),
    Files(Rows),
    Counts(Rows),
}

impl Found {
    fn new(opts: &GrepOpts) -> Self {
        if opts.count_only {
            Found::Counts(Rows::of::<CountRow>(0))
        } else if opts.files_only {
            Found::Files(Rows::of::<FileRow>(0))
        } else {
            Found::Lines(hashline_rows(64))
        }
    }

    fn finish(self) -> RecordBatch {
        let (Found::Lines(rows) | Found::Files(rows) | Found::Counts(rows)) = self;
        rows.finish()
    }
}

#[derive(Clone, Copy)]
enum Source<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
}

impl Source<'_> {
    fn search(
        self,
        searcher: &mut Searcher,
        matcher: &RegexMatcher,
        sink: impl FnMut(u64, &str) -> io::Result<bool>,
    ) {
        match self {
            Source::Path(path) => {
                let _ = searcher.search_path(matcher, path, UTF8(sink));
            }
            Source::Bytes(bytes) => {
                let _ = searcher.search_slice(matcher, bytes, UTF8(sink));
            }
        }
    }
}

fn search_target_file(
    searcher: &mut Searcher,
    matcher: &RegexMatcher,
    source: Source<'_>,
    label: &str,
    found: &mut Found,
) {
    match found {
        Found::Counts(rows) => {
            let mut count: u64 = 0;
            source.search(searcher, matcher, |_, _| {
                count += 1;
                Ok(true)
            });
            if count > 0 || matches!(source, Source::Bytes(_)) {
                rows.push(&CountRow { file: label, count });
            }
        }
        Found::Files(rows) => {
            let mut hit = false;
            source.search(searcher, matcher, |_, _| {
                hit = true;
                Ok(false)
            });
            if hit {
                rows.push(&FileRow { file: label });
            }
        }
        Found::Lines(rows) => source.search(searcher, matcher, |line_number, line| {
            let trimmed = line.strip_suffix('\n').unwrap_or(line);
            let trimmed = trimmed.strip_suffix('\r').unwrap_or(trimmed);
            push_hashline_row(rows, label, line_number, trimmed);
            Ok(true)
        }),
    }
}

fn quiet_result(session: &mut Session, hit: bool) -> Run {
    if !hit {
        session.report_status(Status::FAILURE);
    }
    Ok(Value::Empty)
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
        Flag::short_switch('R', "same as -r"),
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
            "accepted; every row already names its file",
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
    ..Signature::BASE
};

builtin!(Grep, &SIGNATURE, run, reads_input = reads_input);

fn pattern_of(opts: &GrepOpts) -> Result<&String, StructuredDiagnostic> {
    opts.positional.first().ok_or_else(|| {
        StructuredDiagnostic::new(
            Code::Args,
            "grep requires a search pattern",
            None,
            Some("usage: grep [-iqrnFwvlc] [--include <glob>] <pattern> [path...]".to_string()),
        )
    })
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let opts = parse_grep_opts(args)?;
    let pattern = pattern_of(&opts)?;
    let matcher = grep_matcher(
        pattern,
        opts.case_insensitive,
        opts.fixed_strings,
        opts.word_match,
        opts.extended,
    )?;
    let mut searcher = SearcherBuilder::new().invert_match(opts.invert).build();
    if opts.positional.len() == 1 && !(opts.recursive && matches!(input, Value::Empty)) {
        let bytes = match input {
            Value::Batch(batch) if batch.schema().text_form().is_none() => {
                return grep_table(session, &opts, &matcher, batch);
            }
            text => text.into_text_bytes(),
        };
        if opts.quiet {
            let mut hit = false;
            Source::Bytes(&bytes).search(&mut searcher, &matcher, |_, _| {
                hit = true;
                Ok(false)
            });
            return quiet_result(session, hit);
        }
        let mut found = Found::new(&opts);
        search_target_file(
            &mut searcher,
            &matcher,
            Source::Bytes(&bytes),
            "<stdin>",
            &mut found,
        );
        return Ok(Value::from_batch(found.finish()));
    }
    let paths: Vec<&str> = if opts.positional.len() > 1 {
        opts.positional[1..].iter().map(String::as_str).collect()
    } else {
        vec!["."]
    };
    let mut found = Found::new(&opts);
    let mut hit = false;
    for path_arg in paths {
        let target = resolve_path(session, path_arg);
        let unusable = match std::fs::metadata(&target) {
            Err(e) => Some(describe(&e)),
            Ok(meta) if meta.is_dir() && !opts.recursive => Some("Is a directory".to_string()),
            Ok(_) => None,
        };
        if let Some(reason) = unusable {
            if opts.no_messages {
                session.report_status(Status::USAGE);
            } else {
                fail(session, Code::Grep, format!("grep: {path_arg}: {reason}"));
            }
            continue;
        }
        for entry_res in WalkBuilder::new(&target).build() {
            check_killed(session)?;
            let Ok(entry) = entry_res else {
                continue;
            };
            if !entry.file_type().is_some_and(|ft| ft.is_file())
                || !path_matches_filters(&opts, entry.path())
            {
                continue;
            }
            let path = entry.path();
            session.record_read(path);
            if opts.quiet {
                Source::Path(path).search(&mut searcher, &matcher, |_, _| {
                    hit = true;
                    Ok(false)
                });
            } else {
                let label = path.to_string_lossy();
                search_target_file(
                    &mut searcher,
                    &matcher,
                    Source::Path(path),
                    &label,
                    &mut found,
                );
            }
            if hit {
                break;
            }
        }
        if hit {
            break;
        }
    }
    if opts.quiet {
        return quiet_result(session, hit);
    }
    Ok(Value::from_batch(found.finish()))
}

fn reads_input(args: &[String]) -> bool {
    !parse_grep_opts(args).is_ok_and(|o| o.positional.len() > 1 || o.recursive)
}

struct GrepOpts {
    case_insensitive: bool,
    extended: bool,
    fixed_strings: bool,
    word_match: bool,
    invert: bool,
    files_only: bool,
    count_only: bool,
    quiet: bool,
    line_numbers: bool,
    recursive: bool,
    no_messages: bool,
    includes: Option<GlobSet>,
    excludes: Option<GlobSet>,
    positional: Vec<String>,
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
    Ok(GrepOpts {
        case_insensitive: args.has("ignore-case"),
        extended: args.last_of(&["E", "G", "P"]).is_some_and(|f| f != "G"),
        fixed_strings: args.has("fixed-strings"),
        word_match: args.has("word-regexp"),
        invert: args.has("invert-match"),
        files_only: args.has("files-with-matches"),
        count_only: args.has("count"),
        line_numbers: args.has("line-number"),
        quiet: args.has("quiet") || args.has("silent"),
        recursive: args.has("recursive") || args.has("R"),
        no_messages: args.has("no-messages"),
        includes: build_globset(&globs("include"))?,
        excludes: build_globset(&globs("exclude"))?,
        positional: args.operands.iter().map(|&s| s.to_string()).collect(),
    })
}

fn path_matches_filters(opts: &GrepOpts, path: &Path) -> bool {
    let fname = path.file_name().and_then(|n| n.to_str()).unwrap_or("");
    if let Some(inc) = &opts.includes
        && !inc.is_match(path)
        && !inc.is_match(fname)
    {
        return false;
    }
    if let Some(exc) = &opts.excludes
        && (exc.is_match(path) || exc.is_match(fname))
    {
        return false;
    }
    true
}

fn grep_table(
    session: &mut Session,
    opts: &GrepOpts,
    matcher: &RegexMatcher,
    mut batch: RecordBatch,
) -> Result<Value, StructuredDiagnostic> {
    let cols = batch
        .schema()
        .text_column()
        .or_else(|| batch.col_index("text"))
        .map_or(0..batch.ncols(), |col| col..col + 1);
    let mut line = Vec::new();
    let mut scratch = String::new();
    let mut seen = 0u64;
    let mut numbers = Vec::new();
    let mut matched = false;
    batch.retain_rows(|row| {
        seen += 1;
        let bytes = match (cols.len(), row.get(cols.start)) {
            (1, Datum::Str(text)) => text.as_bytes(),
            _ => {
                line.clear();
                row.write_line(cols.clone(), &mut line, &mut scratch);
                &line
            }
        };
        let kept = matcher.is_match(bytes).is_ok_and(|hit| hit) != opts.invert;
        if kept {
            matched = true;
            if opts.line_numbers {
                numbers.push(seen);
            }
        }
        kept
    });
    if opts.quiet {
        return quiet_result(session, matched);
    }
    if opts.count_only {
        let mut counts = Rows::of::<CountRow>(0);
        counts.push(&CountRow {
            file: "<input>",
            count: batch.nrows() as u64,
        });
        return Ok(Value::from_batch(counts.finish()));
    }
    if opts.files_only {
        let file_col = batch.col_index("file");
        let mut files = Rows::of::<FileRow>(0);
        let mut named = FxHashSet::default();
        for row in batch.rows() {
            let file = file_col.and_then(|col| row.get(col).as_str());
            if named.insert(file) {
                files.push(&FileRow {
                    file: file.unwrap_or("<input>"),
                });
            }
        }
        return Ok(Value::from_batch(files.finish()));
    }
    if opts.line_numbers && batch.col_index("line").is_none() {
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
        return Ok(Value::from_batch(rows.finish()));
    }
    Ok(Value::from_batch(batch))
}

const CHUNK: usize = 256 * 1024;

struct Keep {
    window: Window,
    seen: u64,
    kept: u64,
    rows: Rows,
    ring: VecDeque<(usize, u64, String)>,
}

impl Keep {
    fn full(&self) -> bool {
        match self.window {
            Window::First(n) => self.kept >= n,
            Window::Last(n) => n == 0,
            Window::From(_) => false,
        }
    }

    fn offer(&mut self, files: &[&str], file: usize, line: u64, text: &[u8]) -> bool {
        let text = String::from_utf8_lossy(text);
        match self.window {
            Window::First(_) => {
                push_hashline_row(&mut self.rows, files[file], line, &text);
                self.kept += 1;
            }
            Window::Last(n) => {
                if self.ring.len() as u64 == n {
                    self.ring.pop_front();
                }
                self.ring.push_back((file, line, text.into_owned()));
            }
            Window::From(from) => {
                self.seen += 1;
                if self.seen >= from {
                    push_hashline_row(&mut self.rows, files[file], line, &text);
                }
            }
        }
        !self.full()
    }

    fn finish(mut self, files: &[&str]) -> RecordBatch {
        for (file, line, text) in self.ring {
            push_hashline_row(&mut self.rows, files[file], line, &text);
        }
        self.rows.finish()
    }
}

type Each<'a> = &'a mut dyn FnMut(u64, &[u8]) -> bool;

struct Lines<'a> {
    base: u64,
    each: Each<'a>,
}

impl Sink for Lines<'_> {
    type Error = io::Error;

    fn matched(&mut self, _: &Searcher, found: &SinkMatch<'_>) -> Result<bool, io::Error> {
        let bytes = found.bytes();
        let text = bytes.strip_suffix(b"\n").unwrap_or(bytes);
        let line = self.base + found.line_number().unwrap_or(0);
        Ok((self.each)(line, text))
    }
}

fn newlines(bytes: &[u8]) -> u64 {
    bytes.iter().filter(|&&b| b == b'\n').count() as u64
}

fn read_fill(file: &mut std::fs::File, buf: &mut [u8]) -> io::Result<usize> {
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
    matcher: &'a RegexMatcher,
    searcher: Searcher,
    invert: bool,
    numbered: bool,
    buf: Vec<u8>,
}

impl Scan<'_> {
    fn file(&mut self, file: &mut std::fs::File, each: Each<'_>) -> io::Result<()> {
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
        let bytes = &self.buf[..end];
        if memchr::memchr(b'\r', bytes).is_none() && std::str::from_utf8(bytes).is_ok() {
            let mut stopped = false;
            let mut watch = |line: u64, text: &[u8]| {
                let go = each(line, text);
                stopped = !go;
                go
            };
            let sink = Lines {
                base,
                each: &mut watch,
            };
            let _ = self.searcher.search_slice(self.matcher, bytes, sink);
            !stopped
        } else {
            self.by_row(bytes, base, each)
        }
    }

    fn by_row(&self, bytes: &[u8], base: u64, each: Each<'_>) -> bool {
        let mut start = 0;
        let mut line = base;
        while start < bytes.len() {
            let end = memchr::memchr(b'\n', &bytes[start..]).map_or(bytes.len(), |at| start + at);
            let stop = if end > start && bytes[end - 1] == b'\r' {
                end - 1
            } else {
                end
            };
            line += 1;
            let text = String::from_utf8_lossy(&bytes[start..stop]);
            let hit = self.matcher.is_match(text.as_bytes()).is_ok_and(|hit| hit);
            if hit != self.invert && !each(line, &bytes[start..stop]) {
                return false;
            }
            start = end + 1;
        }
        true
    }
}

pub(super) fn grep_files(session: &mut Session, files: &[&str], plan: &GrepPlan) -> Run {
    let matcher = plan.matcher()?;
    let mut scan = Scan {
        matcher: &matcher,
        searcher: SearcherBuilder::new()
            .invert_match(plan.invert)
            .line_number(!plan.count)
            .bom_sniffing(false)
            .build(),
        invert: plan.invert,
        numbered: !plan.count,
        buf: vec![0; CHUNK],
    };
    let mut keep = Keep {
        window: plan.window,
        seen: 0,
        kept: 0,
        rows: hashline_rows(0),
        ring: VecDeque::new(),
    };
    let mut total = 0u64;
    for (index, &operand) in files.iter().enumerate() {
        let path = resolve_path(session, operand);
        let opened = std::fs::File::open(&path);
        if opened.is_ok() {
            session.record_read(&path);
        }
        let result = if plan.count || !keep.full() {
            opened.and_then(|mut file| {
                if plan.count {
                    scan.file(&mut file, &mut |_, _| {
                        total += 1;
                        true
                    })
                } else {
                    scan.file(&mut file, &mut |line, text| {
                        keep.offer(files, index, line, text)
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
    if plan.count {
        let mut counts = Rows::of::<CountRow>(0);
        counts.push(&CountRow {
            file: "<input>",
            count: total,
        });
        return Ok(Value::from_batch(counts.finish()));
    }
    Ok(Value::from_batch(keep.finish(files)))
}
