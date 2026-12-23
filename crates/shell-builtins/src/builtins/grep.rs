use std::borrow::Cow;
use std::cell::Cell;
use std::collections::VecDeque;
use std::fs::File;
use std::io;
use std::path::Path;
use std::rc::Rc;

use globset::{Glob, GlobSet, GlobSetBuilder};
use grep_matcher::Matcher;
use grep_searcher::{Searcher, SearcherBuilder, sinks::Bytes};
use rustc_hash::FxHashSet;
use shell_core::Session;
use shell_core::exec::{StreamOut, open_stdin_reader};
use shell_core::value::{
    CellValue, Code, Column, Datum, Line, Record, RecordBatch, Rows, Schema, Status,
    StructuredDiagnostic, Value, record, write_u64_ascii,
};

use super::common::{
    GrepPlan, HASHLINE_COLUMNS, Pattern, RowText, Window, check_killed, hashline_rows,
    open_file_operand, push_hashline_line, raw_lines, resolve_path, row_text, usage_error,
};
use super::fs_ops::{describe, fail, fail_io};
use super::line_matcher::LineMatcher;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, InputMode, Run, Signature};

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

fn prefixed_lines<const LABELED: bool, const NUMBERED: bool>(
    batch: &RecordBatch,
    out: &mut Vec<u8>,
) {
    let schema = batch.schema();
    let file = schema.index_of("file").filter(|_| LABELED);
    let line = schema.index_of("line").filter(|_| NUMBERED);
    let Some(text) = schema.text_column() else {
        return;
    };
    let mut scratch = String::new();
    for row in batch.rows() {
        for col in [file, line].into_iter().flatten() {
            out.extend_from_slice(row.get(col).text(&mut scratch).as_bytes());
            out.push(b':');
        }
        row.write_text_line(text, out, &mut scratch);
        if out.last() != Some(&b'\n') {
            out.push(b'\n');
        }
    }
}

#[derive(Clone, Copy)]
struct Prefix {
    file: bool,
    line: bool,
}

impl Prefix {
    const NONE: Self = Self {
        file: false,
        line: false,
    };
}

fn match_rows(prefix: Prefix) -> Rows {
    let form = match (prefix.file, prefix.line) {
        (false, false) => return hashline_rows(64),
        (true, false) => prefixed_lines::<true, false>,
        (false, true) => prefixed_lines::<false, true>,
        (true, true) => prefixed_lines::<true, true>,
    };
    Rows::with_capacity(Schema::of(HASHLINE_COLUMNS).with_text_form(form), 64)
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

enum TextSink {
    Buffered(Vec<u8>),
    Stream(StreamOut),
}

impl TextSink {
    fn open(session: &Session) -> Self {
        match StreamOut::open(&session.fds) {
            Some(stream) => Self::Stream(stream),
            None => Self::Buffered(Vec::new()),
        }
    }

    fn write_match(&mut self, label: &str, prefix: Prefix, line_number: u64, raw: &[u8]) -> bool {
        let mut scratch = [0u8; 24];
        match self {
            TextSink::Buffered(out) => {
                if prefix.file {
                    out.extend_from_slice(label.as_bytes());
                    out.push(b':');
                }
                if prefix.line {
                    let _ = write_u64_ascii(out, line_number);
                    out.push(b':');
                }
                out.extend_from_slice(raw);
                if !raw.ends_with(b"\n") {
                    out.push(b'\n');
                }
                true
            }
            TextSink::Stream(stream) => {
                if prefix.file
                    && (stream.write_bytes(label.as_bytes()).is_err()
                        || stream.write_bytes(b":").is_err())
                {
                    return false;
                }
                if prefix.line {
                    let mut cur: &mut [u8] = &mut scratch;
                    let start_len = cur.len();
                    let _ = write_u64_ascii(&mut cur, line_number);
                    let written = start_len - cur.len();
                    if stream.write_bytes(&scratch[..written]).is_err()
                        || stream.write_bytes(b":").is_err()
                    {
                        return false;
                    }
                }
                if stream.write_bytes(raw).is_err() {
                    return false;
                }
                if !raw.ends_with(b"\n") && stream.write_bytes(b"\n").is_err() {
                    return false;
                }
                true
            }
        }
    }

    fn finish(self) -> Value {
        match self {
            TextSink::Buffered(out) => Value::from_bytes(out),
            TextSink::Stream(stream) => {
                let _ = stream.finish();
                Value::Empty
            }
        }
    }
}

enum Collect {
    Quiet,
    Lines(Rows),
    Text { out: TextSink, prefix: Prefix },
    Files(Rows),
    Counts(Rows),
}

struct Found {
    collect: Collect,
    selected: bool,
    binary: Vec<String>,
    left: u64,
}

impl Found {
    fn new(session: &Session, output: Output, labeled: bool, text: bool, most: u64) -> Self {
        let collect = match output {
            Output::Quiet => Collect::Quiet,
            Output::Count => Collect::Counts(count_rows(labeled)),
            Output::Files => Collect::Files(Rows::of::<FileRow>(0)),
            Output::Lines { numbered } if text => Collect::Text {
                out: TextSink::open(session),
                prefix: Prefix {
                    file: labeled,
                    line: numbered,
                },
            },
            Output::Lines { numbered } => Collect::Lines(match_rows(Prefix {
                file: labeled,
                line: numbered,
            })),
        };
        Self {
            collect,
            selected: false,
            binary: Vec::new(),
            left: most,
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
        self.left == 0 || matches!(self.collect, Collect::Quiet) && self.selected
    }

    fn finish(self, session: &mut Session, notices: bool) -> Run {
        let quiet = matches!(self.collect, Collect::Quiet);
        settle(session, self.selected, quiet);
        if notices {
            report_binary(session, &self.binary);
        }
        Ok(match self.collect {
            Collect::Quiet => Value::Empty,
            Collect::Text { out, .. } => out.finish(),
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
    memchr::memchr(0, bytes).is_some()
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
    batch.rows().any(|row| match row.line_bytes(col) {
        Some(line) => has_nul(&line),
        None => row
            .get(col)
            .as_str()
            .is_some_and(|text| has_nul(text.as_bytes())),
    })
}

fn zap_nuls(bytes: &mut [u8]) {
    let mut from = 0;
    while let Some(at) = memchr::memchr(0, &bytes[from..]) {
        bytes[from + at] = b'\n';
        from += at + 1;
    }
}

const BINARY_WINDOW: usize = 98_304;

enum Source<'a> {
    Path(&'a Path),
    Bytes(&'a [u8]),
    Stream(Box<dyn io::Read>, bool),
}

struct NulMap<R> {
    inner: R,
    binary: Rc<Cell<bool>>,
    probe: Vec<u8>,
    probe_pos: usize,
    probed: bool,
    fill_probe: bool,
    align_next: usize,
}

impl<R> NulMap<R> {
    fn new(inner: R, binary: Rc<Cell<bool>>, fill_probe: bool) -> Self {
        Self {
            inner,
            binary,
            probe: Vec::new(),
            probe_pos: 0,
            probed: false,
            fill_probe,
            align_next: 0,
        }
    }
}

impl<R: io::Read> io::Read for NulMap<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if !self.probed {
            self.probed = true;
            self.probe = vec![0u8; BINARY_WINDOW];
            let mut filled = 0;
            if self.fill_probe {
                while filled < BINARY_WINDOW {
                    match self.inner.read(&mut self.probe[filled..]) {
                        Ok(0) => break,
                        Ok(n) => filled += n,
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e),
                    }
                }
            } else {
                loop {
                    match self.inner.read(&mut self.probe[..]) {
                        Ok(n) => {
                            filled = n;
                            break;
                        }
                        Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                        Err(e) => return Err(e),
                    }
                }
            }
            self.probe.truncate(filled);
            if filled == BINARY_WINDOW {
                self.align_next = 32 * 1024;
            }
            if !self.binary.get() && has_nul(&self.probe) {
                self.binary.set(true);
            }
            if self.binary.get() {
                zap_nuls(&mut self.probe);
            }
        }
        if self.probe_pos < self.probe.len() {
            let take = buf.len().min(self.probe.len() - self.probe_pos);
            buf[..take].copy_from_slice(&self.probe[self.probe_pos..self.probe_pos + take]);
            self.probe_pos += take;
            if self.probe_pos == self.probe.len() {
                self.probe = Vec::new();
                self.probe_pos = 0;
            }
            return Ok(take);
        }
        let target = if self.align_next > 0 {
            let cap = buf.len().min(self.align_next);
            &mut buf[..cap]
        } else {
            &mut *buf
        };
        let read = self.inner.read(target)?;
        if self.align_next > 0 {
            self.align_next = self.align_next.saturating_sub(read);
        }
        if !self.binary.get() && has_nul(&buf[..read]) {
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

struct Until<R> {
    reader: R,
    stopped: Rc<Cell<bool>>,
}

impl<R: io::Read> io::Read for Until<R> {
    fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.stopped.get() {
            return Ok(0);
        }
        self.reader.read(buf)
    }
}

fn search_reader(
    searcher: &mut Searcher,
    matcher: &LineMatcher,
    reader: impl io::Read,
    mut sink: impl FnMut(u64, &[u8]) -> io::Result<bool>,
) -> io::Result<()> {
    let stopped = Rc::new(Cell::new(false));
    let until = Until {
        reader,
        stopped: Rc::clone(&stopped),
    };
    let sink = Bytes(|line: u64, raw: &[u8]| {
        if stopped.get() {
            return Ok(false);
        }
        let more = sink(line, raw)?;
        stopped.set(!more);
        Ok(more)
    });
    searcher.search_reader(matcher, until, sink)
}

impl Probed<'_> {
    fn search(
        self,
        searcher: &mut Searcher,
        matcher: &LineMatcher,
        sink: impl FnMut(u64, &[u8]) -> io::Result<bool>,
    ) -> io::Result<()> {
        match self.input {
            Input::Slice(bytes) => search_reader(searcher, matcher, bytes, sink),
            Input::Reader(reader) => search_reader(searcher, matcher, reader, sink),
        }
    }
}

fn probe(source: Source<'_>) -> io::Result<Probed<'_>> {
    let binary = Rc::new(Cell::new(false));
    let input = match source {
        Source::Bytes(bytes) if !has_nul(bytes) => Input::Slice(bytes),
        Source::Bytes(bytes) => {
            Input::Reader(Box::new(NulMap::new(bytes, Rc::clone(&binary), true)))
        }
        Source::Path(path) => Input::Reader(Box::new(NulMap::new(
            File::open(path)?,
            Rc::clone(&binary),
            true,
        ))),
        Source::Stream(reader, regular) => {
            Input::Reader(Box::new(NulMap::new(reader, Rc::clone(&binary), regular)))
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
            let mut binary_hit = false;
            let mut left = found.left;
            let result = probed.search(searcher, matcher, |line_number, raw| {
                hit = true;
                if binary.get() {
                    binary_hit = true;
                    return Ok(false);
                }
                push_hashline_line(rows, label, line_number, Line::new(raw).terminated());
                left -= 1;
                Ok(left > 0)
            });
            if binary_hit {
                found.binary.push(label.to_string());
            }
            found.left = left;
            found.selected |= hit;
            result
        }
        Collect::Text { out, prefix } => {
            let mut hit = false;
            let mut binary_hit = false;
            let mut left = found.left;
            let result = probed.search(searcher, matcher, |line_number, raw| {
                hit = true;
                if binary.get() {
                    binary_hit = true;
                    return Ok(false);
                }
                left -= 1;
                Ok(out.write_match(label, *prefix, line_number, raw) && left > 0)
            });
            if binary_hit {
                found.binary.push(label.to_string());
            }
            found.left = left;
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
    text_tool: true,
    ..Signature::BASE
};

builtin!(
    Grep,
    &SIGNATURE,
    run,
    reads_input = reads_input,
    streams_stdin = streams_stdin
);

fn streams_stdin(args: &[String], _wants_text: bool) -> bool {
    reads_input(args)
}

fn grep_error(mut diag: StructuredDiagnostic) -> StructuredDiagnostic {
    diag.code = Code::Grep;
    diag
}

fn search_stdin(
    session: &Session,
    searcher: &mut Searcher,
    matcher: &LineMatcher,
    input: Value,
    label: &str,
    found: &mut Found,
) -> io::Result<()> {
    match input {
        Value::Empty => match open_stdin_reader(&session.fds) {
            Ok(Some((reader, regular))) => search_target_file(
                searcher,
                matcher,
                Source::Stream(reader, regular),
                label,
                found,
            ),
            Ok(None) => search_target_file(searcher, matcher, Source::Bytes(&[]), label, found),
            Err(e) => Err(e),
        },
        other => {
            let bytes = separate_lines(other);
            search_target_file(searcher, matcher, Source::Bytes(&bytes), label, found)
        }
    }
}

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    first_matches(session, args, input, u64::MAX)
}

pub(crate) fn prints_lines(args: &[String]) -> bool {
    parse_grep_opts(args).is_ok_and(|opts| matches!(opts.output, Output::Lines { .. }))
}

pub(crate) fn first_matches(
    session: &mut Session,
    args: &[String],
    input: Value,
    most: u64,
) -> Run {
    let mut opts = parse_grep_opts(args)?;
    if !opts.paths.is_empty() && session.fds.discards_output() {
        opts.output = match opts.output {
            Output::Quiet => Output::Quiet,
            Output::Count | Output::Files | Output::Lines { .. } => Output::Files,
        };
    }
    let matcher = opts.pattern.matcher().map_err(grep_error)?;
    let mut searcher = SearcherBuilder::new()
        .invert_match(opts.invert)
        .bom_sniffing(false)
        .build();
    if opts.paths.is_empty() && !opts.recursive {
        let mut found = Found::new(
            session,
            opts.output,
            opts.with_filename,
            session.fds.wants_text(),
            most,
        );
        let input = match input {
            Value::Batch(batch) if !holds_nul(&batch) => match row_text(&batch) {
                Some(text) => return grep_table(session, &opts, &matcher, batch, &text),
                None => Value::Batch(batch),
            },
            other => other,
        };
        if let Err(e) = search_stdin(session, &mut searcher, &matcher, input, STDIN, &mut found) {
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
    let mut found = Found::new(
        session,
        opts.output,
        labeled,
        session.fds.wants_text(),
        most,
    );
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
            Target::Stdin => match stdin.take() {
                Some(value) => {
                    search_stdin(session, &mut searcher, &matcher, value, label, &mut found)
                }
                None => search_target_file(
                    &mut searcher,
                    &matcher,
                    Source::Bytes(&[]),
                    label,
                    &mut found,
                ),
            },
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
            session.cwd.to_path_buf()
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
        return Err(usage_error(
            "grep requires a search pattern",
            "grep [-iqrnFwvlc] [--include <glob>] <pattern> [path...]",
        ));
    };
    let matchers = ["E", "F", "G", "P"].iter().filter(|flag| args.has(flag));
    if matchers.count() > 1 {
        return Err(usage_error(
            "grep: conflicting matchers specified",
            "grep [-E | -F | -G | -P] <pattern> [path...]",
        ));
    }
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
            extended: args.has("E") || args.has("P"),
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

pub(crate) fn stream_plan(args: &[String]) -> Option<GrepPlan> {
    let GrepOpts {
        pattern,
        invert,
        output: output @ (Output::Count | Output::Lines { numbered: false }),
        recursive: false,
        follow: false,
        with_filename: false,
        no_messages: false,
        includes: None,
        excludes: None,
        paths,
    } = parse_grep_opts(args).ok()?
    else {
        return None;
    };
    paths.is_empty().then_some(GrepPlan {
        pattern,
        invert,
        count: matches!(output, Output::Count),
        window: Window::From(1),
    })
}

fn grep_table(
    session: &mut Session,
    opts: &GrepOpts,
    matcher: &LineMatcher,
    mut batch: RecordBatch,
    text: &RowText,
) -> Result<Value, StructuredDiagnostic> {
    let mut printed = match text {
        RowText::Cells => None,
        RowText::Printed(bytes) => Some(raw_lines(bytes)),
    };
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
    let prefixed = numbered || opts.with_filename && matches!(opts.output, Output::Lines { .. });
    let mut text_out = prefixed.then(Vec::new);
    batch.retain_rows(|row| {
        seen += 1;
        let exact = match printed.as_mut().and_then(Iterator::next) {
            Some(line) => Some(Cow::Borrowed(line.strip_suffix(b"\n").unwrap_or(line))),
            None if cols.len() == 1 => row.line_bytes(cols.start),
            None => None,
        };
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
        if kept && let Some(out) = &mut text_out {
            if opts.with_filename {
                out.extend_from_slice(STDIN.as_bytes());
                out.push(b':');
            }
            if numbered {
                let _ = write_u64_ascii(out, seen);
                out.push(b':');
            }
            out.extend_from_slice(bytes);
            out.push(b'\n');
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
        Output::Lines { .. } => {
            let Some(out) = text_out else {
                batch.end_lines();
                return Ok(Value::from_batch(batch));
            };
            if session.fds.wants_text() {
                return Ok(Value::from_bytes(out));
            }
            let plain = matches!(text, RowText::Cells) && !opts.with_filename;
            Ok(Value::from_batch(match batch.col_index("line") {
                None if plain => number_rows(&batch, &numbers),
                Some(line) if plain && holds(&batch, line, &numbers) => {
                    batch.end_lines();
                    if batch.schema().text_column().is_some() {
                        batch.set_text_form(prefixed_lines::<false, true>);
                    }
                    batch
                }
                _ => with_printed(&batch, &out),
            }))
        }
    }
}

fn holds(batch: &RecordBatch, line: usize, numbers: &[u64]) -> bool {
    batch
        .rows()
        .zip(numbers)
        .all(|(row, &n)| matches!(row.get(line), Datum::UInt(at) if at == n))
}

fn number_rows(batch: &RecordBatch, numbers: &[u64]) -> RecordBatch {
    let mut columns = vec![Column::new("line")];
    columns.extend(batch.schema().columns().iter().cloned());
    let mut schema = Schema::from(columns);
    if schema.text_column().is_some() {
        schema = schema.with_text_form(prefixed_lines::<false, true>);
    }
    let mut rows = Rows::new(schema);
    for (row, &number) in batch.rows().zip(numbers) {
        rows.push_with(|out| {
            out.put(Datum::UInt(number));
            row.iter().for_each(|cell| out.put(cell));
        });
    }
    rows.finish()
}

fn with_printed(batch: &RecordBatch, printed: &[u8]) -> RecordBatch {
    let kept = batch
        .schema()
        .columns()
        .iter()
        .filter(|c| c.name() != "printed");
    let mut columns: Vec<Column> = kept.cloned().map(Column::unmarked).collect();
    columns.push(Column::new("printed").text());
    let old = batch.col_index("printed");
    let mut rows = Rows::new(Schema::from(columns));
    for (row, line) in batch.rows().zip(raw_lines(printed)) {
        rows.push_with(|out| {
            row.iter()
                .enumerate()
                .filter(|(col, _)| Some(*col) != old)
                .for_each(|(_, cell)| out.put(cell));
            Line::new(line).put(out);
        });
    }
    rows.finish()
}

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

pub(super) fn grep_files(session: &mut Session, files: &[&str], plan: &GrepPlan) -> Run {
    let matcher = plan.pattern.matcher()?;
    let mut searcher = SearcherBuilder::new()
        .invert_match(plan.invert)
        .bom_sniffing(false)
        .build();
    let binary = Rc::new(Cell::new(false));
    let raw_text = !plan.count && session.fds.wants_text() && plan.window == Window::From(1);
    let mut text_out = raw_text.then(|| TextSink::open(session));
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
        let opened = open_file_operand(session, operand);
        let result = if plan.count || raw_text || !keep.full() {
            opened.and_then(|file| {
                let reader = NulMap::new(file, Rc::clone(&binary), true);
                if plan.count {
                    search_reader(&mut searcher, &matcher, reader, |_, _| {
                        total += 1;
                        Ok(true)
                    })
                } else if let Some(sink) = text_out.as_mut() {
                    search_reader(&mut searcher, &matcher, reader, |line, raw| {
                        if binary.get() {
                            return Ok(keep.found_binary());
                        }
                        keep.offered = true;
                        Ok(sink.write_match(operand, Prefix::NONE, line, raw))
                    })
                } else {
                    search_reader(&mut searcher, &matcher, reader, |line, raw| {
                        if binary.get() {
                            Ok(keep.found_binary())
                        } else {
                            Ok(keep.offer(files, index, line, raw))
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
    if let Some(sink) = text_out {
        return Ok(sink.finish());
    }
    Ok(Value::from_batch(keep.finish(files)))
}
