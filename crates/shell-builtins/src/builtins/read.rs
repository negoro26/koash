use std::collections::BTreeMap;
use std::fs::File;
use std::io::{ErrorKind, Read as _, Seek, SeekFrom};
use std::os::fd::{AsFd, BorrowedFd};
use std::time::{Duration, Instant};

use nix::errno::Errno;
use nix::poll::{PollFd, PollFlags, PollTimeout, poll};

use shell_core::exec::sink::Terminal;
use shell_core::value::{Code, Status, Value};
use shell_core::{ByteSource, Endpoint, Session, Stream, VarValue, Variable};
use shell_syntax::ast::Name;

use super::declare::Target;
use super::fs_ops::fail;
use crate::builtin;
use shell_core::exec::args::Args;
use shell_core::exec::builtin::{Flag, Run, Signature, TxPolicy};
use shell_core::exec::sink::Sink;

static SIGNATURE: Signature = Signature {
    name: "read",
    description: "Read one record from standard input into variables",
    flags: &[
        Flag::switch('r', "raw", "backslashes are literal"),
        Flag::valued('a', "array", "assign the fields to array ARR"),
        Flag::valued(
            'd',
            "delim",
            "end the record at the first character of DELIM",
        ),
        Flag::valued('n', "chars", "read at most N characters"),
        Flag::valued(
            'N',
            "exactly",
            "read exactly N characters, delimiters included",
        ),
        Flag::valued('u', "fd", "read from descriptor FD"),
        Flag::valued('p', "prompt", "write PROMPT before reading"),
        Flag::switch('s', "silent", "do not echo what is typed"),
        Flag::valued('t', "timeout", "give up after SECONDS (status 142)"),
    ],
    tx: TxPolicy::Skip,
    strict_options: true,
    ..Signature::BASE
};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ScanEnd {
    Delim,
    Limit,
    Eof,
    Timeout,
}

enum ScanState {
    Plain,
    AfterBackslash,
    EscapedTail,
}

pub(super) struct Record {
    pub(super) bytes: Vec<u8>,
    pub(super) escaped: Vec<bool>,
    pub(super) end: ScanEnd,
}

pub(super) struct FileSource {
    file: File,
    base: u64,
    buf: Vec<u8>,
    at: usize,
    eof: bool,
    regular: bool,
    ahead: bool,
    deadline: Option<Instant>,
}

impl FileSource {
    fn new(mut file: File) -> std::io::Result<Self> {
        let regular = file.metadata().is_ok_and(|m| m.is_file());
        let base = if regular { file.stream_position()? } else { 0 };
        Ok(Self {
            file,
            base,
            buf: Vec::new(),
            at: 0,
            eof: false,
            regular,
            ahead: false,
            deadline: None,
        })
    }

    fn next(&mut self) -> std::io::Result<Option<u8>> {
        if self.at >= self.buf.len() && !self.eof {
            if let Some(deadline) = self.deadline.filter(|_| !self.regular) {
                wait_readable(self.file.as_fd(), deadline)?;
            }
            let cap = match (self.ahead, self.regular) {
                (true, _) => 64 * 1024,
                (false, true) => 8192,
                (false, false) => 1,
            };
            self.buf.clear();
            self.buf.resize(cap, 0);
            let read = self.file.read(&mut self.buf)?;
            if read == 0 {
                self.eof = true;
                self.buf.clear();
            } else {
                self.buf.truncate(read);
                self.at = 0;
            }
        }
        if self.at >= self.buf.len() {
            return Ok(None);
        }
        let b = self.buf[self.at];
        self.at += 1;
        Ok(Some(b))
    }
}

pub(super) enum Source<'a> {
    Slice(&'a [u8], usize),
    Buffered(&'a ByteSource),
    File(FileSource),
    Tty(std::io::StdinLock<'a>, Option<Instant>),
    Dead,
}

impl Source<'_> {
    fn next_byte(&mut self) -> std::io::Result<Option<u8>> {
        match self {
            Self::Slice(bytes, pos) => {
                let b = bytes.get(*pos).copied();
                *pos += usize::from(b.is_some());
                Ok(b)
            }
            Self::Buffered(src) => Ok(src.read_byte()),
            Self::File(file) => file.next(),
            Self::Tty(stdin, deadline) => {
                if let Some(deadline) = *deadline {
                    wait_readable(stdin.as_fd(), deadline)?;
                }
                stdin.bytes().next().transpose()
            }
            Self::Dead => Ok(None),
        }
    }

    pub(super) fn read_ahead(&mut self) {
        if let Self::File(file) = self {
            file.ahead = true;
        }
    }

    pub(super) fn read_until(&mut self, delim: u8, out: &mut Vec<u8>) -> std::io::Result<bool> {
        loop {
            let ready = self.buffered();
            let found = memchr::memchr(delim, ready);
            let count = found.unwrap_or(ready.len());
            out.extend_from_slice(&ready[..count]);
            self.consume(count);
            match self.next_byte()? {
                None => return Ok(false),
                Some(b) if b == delim => return Ok(true),
                Some(b) => out.push(b),
            }
        }
    }

    fn buffered(&self) -> &[u8] {
        match self {
            Self::Slice(bytes, pos) => &bytes[*pos..],
            Self::File(file) => file.buf.get(file.at..).unwrap_or_default(),
            Self::Buffered(_) | Self::Tty(..) | Self::Dead => &[],
        }
    }

    fn consume(&mut self, count: usize) {
        match self {
            Self::Slice(_, pos) => *pos += count,
            Self::File(file) => file.at += count,
            Self::Buffered(_) | Self::Tty(..) | Self::Dead => {}
        }
    }

    fn set_deadline(&mut self, at: Instant) {
        match self {
            Self::File(file) => file.deadline = Some(at),
            Self::Tty(_, deadline) => *deadline = Some(at),
            _ => {}
        }
    }

    fn ready_now(&mut self) -> bool {
        match self {
            Self::Slice(bytes, pos) => *pos < bytes.len(),
            Self::Buffered(_) => true,
            Self::File(file) => poll_ready(file.file.as_fd()),
            Self::Tty(stdin, _) => poll_ready(stdin.as_fd()),
            Self::Dead => false,
        }
    }

    pub(super) fn rewind(&mut self) -> std::io::Result<()> {
        if let Self::File(file) = self
            && file.at < file.buf.len()
        {
            file.file
                .seek(SeekFrom::Start(file.base + file.at as u64))?;
            file.buf.clear();
            file.at = 0;
        }
        Ok(())
    }
}

fn open_source<'a>(
    endpoint: &'a Endpoint,
    stdin: &'a std::io::Stdin,
) -> std::io::Result<Source<'a>> {
    Ok(match endpoint {
        Endpoint::Bytes(src) => Source::Buffered(src),
        Endpoint::File(fd) => {
            let file = File::from(fd.try_clone()?);
            Source::File(FileSource::new(file)?)
        }
        Endpoint::Tty(Stream::In) => Source::Tty(stdin.lock(), None),
        _ => Source::Dead,
    })
}

fn wait_readable(fd: BorrowedFd<'_>, deadline: Instant) -> std::io::Result<()> {
    loop {
        let left = deadline.saturating_duration_since(Instant::now());
        let ms = u16::try_from(left.as_millis()).unwrap_or(u16::MAX);
        match poll(
            &mut [PollFd::new(fd, PollFlags::POLLIN)],
            PollTimeout::from(ms),
        ) {
            Ok(0) if left.is_zero() => return Err(ErrorKind::TimedOut.into()),
            Ok(0) | Err(Errno::EINTR) => {}
            Ok(_) => return Ok(()),
            Err(err) => return Err(err.into()),
        }
    }
}

fn poll_ready(fd: BorrowedFd<'_>) -> bool {
    matches!(
        poll(
            &mut [PollFd::new(fd, PollFlags::POLLIN)],
            PollTimeout::from(0_u16)
        ),
        Ok(1)
    )
}

pub(super) struct Input {
    owned: Option<Vec<u8>>,
    endpoint: Endpoint,
}

impl Input {
    pub(super) fn choose(
        session: &mut Session,
        code: Code,
        cmd: &str,
        fd: Option<&str>,
        input: Value,
    ) -> Option<Self> {
        let Some(text) = fd else {
            return Some(Self::new(session, input));
        };
        let endpoint = text.parse().ok().and_then(|n| session.fds.get(n).cloned());
        if matches!(endpoint, None | Some(Endpoint::Closed)) {
            fail(
                session,
                code,
                format!("{cmd}: {text}: invalid file descriptor"),
            );
            return None;
        }
        endpoint.map(|endpoint| Self {
            owned: None,
            endpoint,
        })
    }

    fn new(session: &Session, input: Value) -> Self {
        Self {
            owned: match input {
                Value::Empty => None,
                other => Some(other.into_text_bytes()),
            },
            endpoint: session.fds.get(0).cloned().unwrap_or(Endpoint::Closed),
        }
    }

    pub(super) fn resumable(self) -> Self {
        Self {
            endpoint: match self.owned {
                Some(bytes) => Endpoint::Bytes(ByteSource::new(bytes)),
                None => self.endpoint,
            },
            owned: None,
        }
    }

    pub(super) fn source<'a>(&'a self, stdin: &'a std::io::Stdin) -> Source<'a> {
        match &self.owned {
            Some(bytes) => Source::Slice(bytes, 0),
            None => open_source(&self.endpoint, stdin).unwrap_or(Source::Dead),
        }
    }
}

pub(super) fn option_value<T>(
    session: &mut Session,
    code: Code,
    cmd: &str,
    text: Option<&str>,
    complaint: &str,
    parse: impl FnOnce(&str) -> Option<T>,
) -> Option<Option<T>> {
    let Some(text) = text else {
        return Some(None);
    };
    let parsed = parse(text);
    if parsed.is_none() {
        fail(session, code, format!("{cmd}: {text}: {complaint}"));
    }
    parsed.map(Some)
}

pub(super) fn indexed_name(
    session: &mut Session,
    cmd: &str,
    code: Code,
    word: &str,
) -> Option<Name> {
    let Some(name) = Name::parse(word) else {
        fail(
            session,
            code,
            format!("{cmd}: `{word}': not a valid identifier"),
        );
        return None;
    };
    if matches!(
        session.vars.get(word),
        Some(Variable {
            value: VarValue::Assoc(_),
            ..
        })
    ) {
        fail(
            session,
            code,
            format!("{cmd}: {word}: not an indexed array"),
        );
        return None;
    }
    Some(name)
}

pub(super) fn delimiter(args: &Args) -> u8 {
    args.value("delim")
        .map_or(b'\n', |text| text.bytes().next().unwrap_or(0))
}

pub(super) fn scan_record(
    source: &mut Source<'_>,
    delim: Option<u8>,
    max_chars: Option<usize>,
    raw: bool,
) -> std::io::Result<Record> {
    if max_chars == Some(0) {
        return Ok(Record {
            bytes: Vec::new(),
            escaped: Vec::new(),
            end: ScanEnd::Limit,
        });
    }
    let mut bytes: Vec<u8> = Vec::new();
    let mut escaped: Vec<bool> = Vec::new();
    let mut chars = 0usize;
    let mut state = ScanState::Plain;
    let mut end = ScanEnd::Eof;
    let stop = delim.unwrap_or(0);
    let escape = if raw { stop } else { b'\\' };
    loop {
        if max_chars.is_none() && matches!(state, ScanState::Plain) {
            let ready = source.buffered();
            let plain = memchr::memchr3(stop, escape, 0, ready).unwrap_or(ready.len());
            bytes.extend_from_slice(&ready[..plain]);
            source.consume(plain);
        }
        let b = match source.next_byte() {
            Ok(Some(b)) => b,
            Ok(None) => break,
            Err(err) if err.kind() == ErrorKind::TimedOut => {
                end = ScanEnd::Timeout;
                break;
            }
            Err(err) => return Err(err),
        };
        match state {
            ScanState::EscapedTail if b & 0xC0 == 0x80 => {
                escaped.resize(bytes.len(), false);
                bytes.push(b);
                escaped.push(true);
                continue;
            }
            ScanState::AfterBackslash => {
                state = ScanState::Plain;
                if b == b'\n' || b == 0 {
                    continue;
                }
                escaped.resize(bytes.len(), false);
                bytes.push(b);
                escaped.push(true);
                if b >= 0xC0 {
                    state = ScanState::EscapedTail;
                }
                chars += 1;
                if max_chars.is_some_and(|m| chars >= m) {
                    end = ScanEnd::Limit;
                    break;
                }
                continue;
            }
            ScanState::Plain | ScanState::EscapedTail => state = ScanState::Plain,
        }
        if !raw && b == b'\\' {
            state = ScanState::AfterBackslash;
            continue;
        }
        if delim == Some(b) {
            end = ScanEnd::Delim;
            break;
        }
        if b == 0 {
            continue;
        }
        bytes.push(b);
        chars += 1;
        if max_chars.is_some_and(|m| chars >= m) {
            end = ScanEnd::Limit;
            break;
        }
    }
    Ok(Record {
        bytes,
        escaped,
        end,
    })
}

pub(super) struct Splitter<'a> {
    bytes: &'a [u8],
    escaped: &'a [bool],
    ws: [bool; 256],
    sep: [bool; 256],
    pos: usize,
}

impl<'a> Splitter<'a> {
    pub(super) fn new(bytes: &'a [u8], escaped: &'a [bool], ifs: &'a str) -> Self {
        let mut ws = [false; 256];
        let mut sep = [false; 256];
        for b in ifs.bytes() {
            sep[b as usize] = true;
            if matches!(b, b' ' | b'\t' | b'\n') {
                ws[b as usize] = true;
            }
        }
        Self {
            bytes,
            escaped,
            ws,
            sep,
            pos: 0,
        }
    }

    fn is_escaped(&self, i: usize) -> bool {
        self.escaped.get(i) == Some(&true)
    }

    fn is_ws(&self, i: usize) -> bool {
        !self.is_escaped(i) && self.ws[self.bytes[i] as usize]
    }

    fn is_sep(&self, i: usize) -> bool {
        !self.is_escaped(i) && self.sep[self.bytes[i] as usize]
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len() && self.is_ws(self.pos) {
            self.pos += 1;
        }
    }

    pub(super) fn next_word(&mut self) -> Option<Vec<u8>> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return None;
        }
        let start = self.pos;
        while self.pos < self.bytes.len() && !self.is_sep(self.pos) {
            self.pos += 1;
        }
        let word = self.bytes[start..self.pos].to_vec();
        if self.pos >= self.bytes.len() {
            return Some(word);
        }
        let whitesep = self.is_ws(self.pos);
        self.pos += 1;
        self.skip_ws();
        if whitesep && self.pos < self.bytes.len() && self.is_sep(self.pos) {
            self.pos += 1;
            self.skip_ws();
        }
        Some(word)
    }

    pub(super) fn last_word(&mut self) -> Vec<u8> {
        self.skip_ws();
        if self.pos >= self.bytes.len() {
            return Vec::new();
        }
        let start = self.pos;
        let word = self.next_word();
        if self.pos >= self.bytes.len() {
            return word.unwrap_or_default();
        }
        let mut end = self.bytes.len();
        while end > start && self.is_ws(end - 1) {
            end -= 1;
        }
        self.bytes[start..end].to_vec()
    }

    pub(super) fn all_words(&mut self) -> Vec<Vec<u8>> {
        std::iter::from_fn(|| self.next_word()).collect()
    }
}

builtin!(Read, &SIGNATURE, run);

fn run(session: &mut Session, args: &[String], input: Value) -> Run {
    let args = Args::parse(&SIGNATURE, args)?;
    let raw = args.has("raw");
    let silent = args.has("silent");
    let delim = delimiter(&args);
    let Some(max_chars) = option_value(
        session,
        Code::Read,
        "read",
        args.value("exactly").or(args.value("chars")),
        "invalid number",
        |v| v.parse::<usize>().ok(),
    ) else {
        return Ok(Value::Empty);
    };
    let Some(timeout) = option_value(
        session,
        Code::Read,
        "read",
        args.value("timeout"),
        "invalid timeout specification",
        |v| {
            v.parse::<f64>()
                .ok()
                .and_then(|s| Duration::try_from_secs_f64(s).ok())
        },
    ) else {
        return Ok(Value::Empty);
    };

    let tty_in = matches!(session.fds.get(0), Some(Endpoint::Tty(Stream::In)))
        && nix::unistd::isatty(0).unwrap_or(false);
    if let Some(prompt) = args.value("prompt")
        && tty_in
    {
        Sink::from_fds(&session.fds, Terminal::PLAIN).stderr(prompt.as_bytes().to_vec());
    }

    let stdin = std::io::stdin();
    let _echo = EchoOff::new(&stdin, silent && tty_in);
    let Some(input) = Input::choose(session, Code::Read, "read", args.value("fd"), input) else {
        return Ok(Value::Empty);
    };
    let mut source = input.source(&stdin);
    if timeout.is_some_and(|limit| limit.is_zero()) {
        if !source.ready_now() {
            session.report_status(Status::FAILURE);
        }
        return Ok(Value::Empty);
    }
    if let Some(limit) = timeout {
        source.set_deadline(Instant::now() + limit);
    }
    let exactly = args.has("exactly");
    let scanned = scan_record(&mut source, (!exactly).then_some(delim), max_chars, raw);
    let record = match scanned {
        Ok(record) => record,
        Err(_) => {
            fail(session, Code::Read, "read: input error".to_string());
            return Ok(Value::Empty);
        }
    };
    let _ = source.rewind();
    let ifs = if exactly { "" } else { session.vars.ifs() }.to_string();

    if let Some(arr) = args.value("array") {
        let Some(name) = indexed_name(session, "read", Code::Read, arr) else {
            return Ok(Value::Empty);
        };
        let mut splitter = Splitter::new(&record.bytes, &record.escaped, &ifs);
        let words = splitter.all_words();
        let map: BTreeMap<u64, String> = words
            .into_iter()
            .enumerate()
            .map(|(i, w)| (i as u64, String::from_utf8_lossy(&w).into_owned()))
            .collect();
        if let Err(err) = session.vars.assign(&name, VarValue::Indexed(map)) {
            fail(session, Code::Read, err.to_string());
        }
    } else if args.operands.is_empty() {
        let value = String::from_utf8_lossy(&record.bytes).into_owned();
        if let Some(name) = Name::parse("REPLY")
            && let Err(err) = session.vars.set_scalar(&name, value)
        {
            fail(session, Code::Read, err.to_string());
        }
    } else {
        let mut targets = Vec::with_capacity(args.operands.len());
        for operand in &args.operands {
            let Some(target) = Target::parse(operand) else {
                fail(
                    session,
                    Code::Read,
                    format!("read: `{operand}': not a valid identifier"),
                );
                return Ok(Value::Empty);
            };
            targets.push(target);
        }
        let mut splitter = Splitter::new(&record.bytes, &record.escaped, &ifs);
        let last = targets.len() - 1;
        for (i, target) in targets.iter().enumerate() {
            let word = if i < last {
                splitter.next_word().unwrap_or_default()
            } else {
                splitter.last_word()
            };
            let value = String::from_utf8_lossy(&word).into_owned();
            if let Err(diag) = target.assign(session, value) {
                session.report(diag);
                return Ok(Value::Empty);
            }
        }
    }

    match record.end {
        ScanEnd::Eof => session.report_status(Status::FAILURE),
        ScanEnd::Timeout => session.report_status(Status::READ_TIMEOUT),
        _ => {}
    }
    Ok(Value::Empty)
}

struct EchoOff<'a> {
    stdin: &'a std::io::Stdin,
    saved: Option<nix::sys::termios::Termios>,
}

impl<'a> EchoOff<'a> {
    fn new(stdin: &'a std::io::Stdin, wanted: bool) -> Self {
        use nix::sys::termios::{LocalFlags, SetArg, tcgetattr, tcsetattr};
        let mut saved = None;
        if wanted && let Ok(termios) = tcgetattr(stdin) {
            let mut quiet = termios.clone();
            quiet.local_flags &= !LocalFlags::ECHO;
            if tcsetattr(stdin, SetArg::TCSADRAIN, &quiet).is_ok() {
                saved = Some(termios);
            }
        }
        Self { stdin, saved }
    }
}

impl Drop for EchoOff<'_> {
    fn drop(&mut self) {
        if let Some(termios) = &self.saved {
            let _ = nix::sys::termios::tcsetattr(
                self.stdin,
                nix::sys::termios::SetArg::TCSADRAIN,
                termios,
            );
        }
    }
}
