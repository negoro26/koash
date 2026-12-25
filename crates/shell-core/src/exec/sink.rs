use std::io::{self, IsTerminal, Write};
use std::os::fd::{AsFd, BorrowedFd, RawFd};
use std::sync::mpsc::Sender;

use nix::sys::stat::fstat;
use nix::unistd::{Whence, lseek};

use crate::state::io::{own_stdin, write_offset};
use crate::sys::job_signals::until_ending;
use crate::value::{Code, Status, StructuredDiagnostic, Value};
use crate::{Chunk, Endpoint, Fds, Stream, WriteFaults};

use super::diagnostics::diag;

pub type TerminalRender = fn(Value, &mut dyn Write, Option<&str>);

#[derive(Clone, Copy)]
pub struct Terminal {
    render: Option<TerminalRender>,
    force_surface: bool,
    child_args: &'static [&'static str],
}

impl Terminal {
    pub const PLAIN: Self = Self {
        render: None,
        force_surface: false,
        child_args: &[],
    };

    pub const fn new(
        render: TerminalRender,
        force_surface: bool,
        child_args: &'static [&'static str],
    ) -> Self {
        Self {
            render: Some(render),
            force_surface,
            child_args,
        }
    }

    pub fn child_args(self) -> &'static [&'static str] {
        self.child_args
    }
}

#[derive(Clone)]
pub struct Base {
    fds: [Endpoint; 3],
    terminal: Terminal,
}

#[derive(Clone)]
pub struct Sink {
    fds: [Endpoint; 3],
    terminal: Terminal,
    faults: WriteFaults,
}

struct Watched<'a, W> {
    inner: W,
    faults: &'a WriteFaults,
}

impl<W: Write> Watched<'_, W> {
    fn watch<T>(&self, result: io::Result<T>) -> io::Result<T> {
        if let Err(e) = &result {
            self.faults.record(e);
        }
        result
    }
}

impl<W: Write> Write for Watched<'_, W> {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        let result = self.inner.write(buf);
        self.watch(result)
    }

    fn flush(&mut self) -> io::Result<()> {
        let result = self.inner.flush();
        self.watch(result)
    }
}

fn bad_fd() -> io::Error {
    io::Error::from_raw_os_error(nix::libc::EBADF)
}

fn write_file(fd: BorrowedFd<'_>, bytes: &[u8], faults: &WriteFaults) -> io::Result<()> {
    let room = faults.room_in(fd).min(bytes.len());
    let mut rest = &bytes[..room];
    while !rest.is_empty() {
        match nix::unistd::write(fd, rest) {
            Ok(n) => rest = &rest[n..],
            Err(nix::errno::Errno::EINTR) => {}
            Err(e) => return Err(io::Error::from(e)),
        }
    }
    if room < bytes.len() {
        return Err(io::ErrorKind::FileTooLarge.into());
    }
    Ok(())
}

fn write_slice(endpoint: &Endpoint, rest: &[u8], faults: &WriteFaults) -> io::Result<()> {
    match endpoint {
        Endpoint::Tty(Stream::Out) => {
            let mut out = io::stdout().lock();
            out.flush()?;
            write_file(out.as_fd(), rest, faults)
        }
        Endpoint::Tty(Stream::Err) => write_file(io::stderr().lock().as_fd(), rest, faults),
        Endpoint::File(fd) => write_file(fd.as_fd(), rest, faults),
        Endpoint::Null => Ok(()),
        _ => write_endpoint(endpoint, rest.to_vec(), faults),
    }
}

pub struct StreamOut {
    endpoint: Endpoint,
    faults: WriteFaults,
    buf: Vec<u8>,
}

const STREAM_BUF: usize = 128 * 1024;

impl StreamOut {
    pub fn open(fds: &Fds) -> Option<Self> {
        if !fds.wants_text() {
            return None;
        }
        let endpoint = fds.get(1)?.clone();
        match &endpoint {
            Endpoint::File(_) | Endpoint::Null | Endpoint::Tty(Stream::Out) => Some(Self {
                endpoint,
                faults: fds.faults().clone(),
                buf: Vec::with_capacity(STREAM_BUF),
            }),
            _ => None,
        }
    }

    pub fn feeds_on(&mut self, input: RawFd) -> bool {
        let Some(output) = self.endpoint.raw() else {
            return false;
        };
        let (Ok(from), Ok(to)) = (fstat(input), fstat(output)) else {
            return false;
        };
        if (from.st_dev, from.st_ino) != (to.st_dev, to.st_ino) {
            return false;
        }
        let Ok(at) = lseek(input, 0, Whence::SeekCur) else {
            return false;
        };
        let _ = self.flush_buf();
        fstat(output).is_ok_and(|to| at < write_offset(output, to.st_size))
    }

    pub fn flush_buf(&mut self) -> io::Result<()> {
        if self.buf.is_empty() {
            return Ok(());
        }
        let result = write_slice(&self.endpoint, &self.buf, &self.faults);
        self.buf.clear();
        if let Err(e) = &result {
            self.faults.record(e);
        }
        result
    }

    pub fn write_bytes(&mut self, bytes: &[u8]) -> io::Result<()> {
        if matches!(self.endpoint, Endpoint::Null) || bytes.is_empty() {
            return Ok(());
        }
        if self.buf.is_empty() && bytes.len() >= STREAM_BUF / 2 {
            let result = write_slice(&self.endpoint, bytes, &self.faults);
            if let Err(e) = &result {
                self.faults.record(e);
            }
            return result;
        }
        if self.buf.len() + bytes.len() > self.buf.capacity() {
            self.flush_buf()?;
            if bytes.len() >= self.buf.capacity() {
                let result = write_slice(&self.endpoint, bytes, &self.faults);
                if let Err(e) = &result {
                    self.faults.record(e);
                }
                return result;
            }
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    pub fn finish(mut self) -> io::Result<()> {
        self.flush_buf()
    }
}

impl Write for StreamOut {
    fn write(&mut self, buf: &[u8]) -> io::Result<usize> {
        self.write_bytes(buf)?;
        Ok(buf.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.flush_buf()
    }
}

impl Drop for StreamOut {
    fn drop(&mut self) {
        if !self.buf.is_empty() {
            let _ = self.flush_buf();
        }
    }
}

pub fn open_stdin_reader(fds: &Fds) -> io::Result<Option<(Box<dyn io::Read>, bool)>> {
    match fds.get(0) {
        Some(Endpoint::File(fd)) => {
            let file = std::fs::File::from(fd.try_clone()?);
            let regular = file.metadata().is_ok_and(|m| m.is_file());
            Ok(Some((until_ending(file), regular)))
        }
        Some(Endpoint::Tty(Stream::In)) if !nix::unistd::isatty(0).unwrap_or(true) => {
            Ok(Some((until_ending(own_stdin()?), false)))
        }
        _ => Ok(None),
    }
}

pub(crate) fn write_endpoint(
    endpoint: &Endpoint,
    bytes: Vec<u8>,
    faults: &WriteFaults,
) -> io::Result<()> {
    match endpoint {
        Endpoint::Rpc(rpc) => {
            let chunk = match rpc.stream {
                Stream::Err => Chunk::Stderr(bytes),
                _ => Chunk::Stdout(bytes),
            };
            let _ = rpc.tx.send(chunk);
            Ok(())
        }
        Endpoint::Buffer(buf) => {
            buf.lock()
                .unwrap_or_else(|poisoned| poisoned.into_inner())
                .extend_from_slice(&bytes);
            Ok(())
        }
        Endpoint::Closed | Endpoint::Bytes(_) | Endpoint::Tty(Stream::In) => Err(bad_fd()),
        Endpoint::Tty(_) | Endpoint::File(_) | Endpoint::Null => {
            write_slice(endpoint, &bytes, faults)
        }
    }
}

impl Base {
    pub fn tty(terminal: Terminal) -> Self {
        Self {
            fds: [
                Endpoint::Tty(Stream::In),
                Endpoint::Tty(Stream::Out),
                Endpoint::Tty(Stream::Err),
            ],
            terminal,
        }
    }

    pub fn capture(tx: Sender<Chunk>) -> Self {
        Self {
            fds: [
                Endpoint::Null,
                Endpoint::rpc(Stream::Out, tx.clone()),
                Endpoint::rpc(Stream::Err, tx),
            ],
            terminal: Terminal::PLAIN,
        }
    }

    pub fn terminal(&self) -> Terminal {
        self.terminal
    }

    pub(crate) fn endpoints(&self) -> [Endpoint; 3] {
        self.fds.clone()
    }
}

impl Sink {
    pub fn from_fds(fds: &Fds, terminal: Terminal) -> Self {
        let get = |fd| fds.get(fd).cloned().unwrap_or(Endpoint::Closed);
        Self {
            fds: [get(0), get(1), get(2)],
            terminal,
            faults: fds.faults().clone(),
        }
    }

    pub fn terminal(&self) -> Terminal {
        self.terminal
    }

    pub fn wants_text(&self) -> bool {
        match &self.fds[1] {
            Endpoint::Rpc(_) => false,
            Endpoint::Tty(Stream::Out) => {
                !self.terminal.force_surface && !io::stdout().is_terminal()
            }
            _ => true,
        }
    }

    pub fn emit(&self, value: Value, columns: Option<&str>) {
        match (&self.fds[1], value) {
            (Endpoint::Rpc(rpc), Value::Batch(batch)) => {
                let _ = rpc.tx.send(Chunk::Batch(batch));
            }
            (Endpoint::Tty(Stream::Out), value)
                if self.terminal.force_surface || io::stdout().is_terminal() =>
            {
                if let Some(render) = self.terminal.render {
                    let mut stdout = Watched {
                        inner: io::stdout().lock(),
                        faults: &self.faults,
                    };
                    render(value, &mut stdout, columns);
                } else {
                    let bytes = value.into_text_bytes();
                    if !bytes.is_empty() {
                        self.put_out(&self.fds[1], bytes);
                    }
                }
            }
            (out, value) => {
                let bytes = value.into_text_bytes();
                if !bytes.is_empty() {
                    self.put_out(out, bytes);
                }
            }
        }
    }

    fn put_out(&self, endpoint: &Endpoint, bytes: Vec<u8>) {
        if let Err(e) = write_endpoint(endpoint, bytes, &self.faults) {
            self.faults.record(&e);
        }
    }

    pub fn stdout(&self, bytes: Vec<u8>) {
        self.put_out(&self.fds[1], bytes);
    }

    pub fn stderr(&self, bytes: Vec<u8>) {
        if let Err(e) = write_endpoint(&self.fds[2], bytes, &self.faults) {
            self.faults.raise(&e);
        }
    }

    pub(crate) fn settle(&self, name: &str, write_error: Status, status: Status) -> Status {
        let Some(why) = self.faults.take_failure() else {
            return status;
        };
        self.diag(&diag(Code::Stdout, format!("{name}: write error: {why}")));
        status.max(write_error)
    }

    pub fn stderr_line(&self, line: &str) {
        let mut bytes = Vec::with_capacity(line.len() + 1);
        bytes.extend_from_slice(line.as_bytes());
        bytes.push(b'\n');
        self.stderr(bytes);
    }

    pub fn diag(&self, diag: &StructuredDiagnostic) {
        match &self.fds[2] {
            Endpoint::Rpc(rpc) if rpc.stream == Stream::Err => {
                let _ = rpc.tx.send(Chunk::Diag(Box::new(diag.clone())));
            }
            _ => self.stderr_line(&format!("koa: {diag}")),
        }
    }
}
