use std::os::fd::{AsFd, BorrowedFd, OwnedFd};
use std::sync::atomic::{AtomicI32, AtomicU64, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;

use nix::fcntl::{FcntlArg, OFlag, fcntl};
use nix::sys::stat::{SFlag, fstat};
use nix::unistd::{Whence, lseek};
use shell_syntax::Status;
use std::os::fd::{AsRawFd, RawFd};

use crate::value::{RecordBatch, StructuredDiagnostic};

#[derive(Debug)]
pub enum Chunk {
    Stdout(Vec<u8>),
    Stderr(Vec<u8>),
    Batch(RecordBatch),
    Diag(Box<StructuredDiagnostic>),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stream {
    In,
    Out,
    Err,
}

impl Stream {
    pub fn fd(self) -> u32 {
        match self {
            Stream::In => 0,
            Stream::Out => 1,
            Stream::Err => 2,
        }
    }
}

#[derive(Debug)]
pub struct RpcOut {
    pub stream: Stream,
    pub tx: Sender<Chunk>,
}

#[derive(Debug)]
pub struct ByteSource(Mutex<(Vec<u8>, usize)>);

impl ByteSource {
    pub fn new(data: Vec<u8>) -> Arc<Self> {
        Arc::new(Self(Mutex::new((data, 0))))
    }

    fn lock(&self) -> MutexGuard<'_, (Vec<u8>, usize)> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    pub fn take_rest(&self) -> Vec<u8> {
        let mut guard = self.lock();
        let (data, cursor) = &mut *guard;
        let rest = data[*cursor..].to_vec();
        *cursor = data.len();
        rest
    }

    pub fn read_line(&self) -> Option<Vec<u8>> {
        let mut guard = self.lock();
        let (data, cursor) = &mut *guard;
        let rest = &data[*cursor..];
        if rest.is_empty() {
            return None;
        }
        let end = rest
            .iter()
            .position(|&b| b == b'\n')
            .map_or(rest.len(), |i| i + 1);
        let line = rest[..end].to_vec();
        *cursor += end;
        Some(line)
    }

    pub fn read_byte(&self) -> Option<u8> {
        let mut guard = self.lock();
        let (data, cursor) = &mut *guard;
        let b = data.get(*cursor).copied()?;
        *cursor += 1;
        Some(b)
    }
}

#[derive(Debug, Clone)]
pub enum Endpoint {
    Closed,
    Null,
    Tty(Stream),
    Rpc(Arc<RpcOut>),
    Buffer(Arc<Capture>),
    File(Arc<OwnedFd>),
    Bytes(Arc<ByteSource>),
}

/// The output of a `$( )` or of a builtin before a pipe. A program in the background writes to it
/// through a pipe of its own and may outlive the command that started it.
#[derive(Debug, Default)]
pub struct Capture {
    state: Mutex<Captured>,
    closed: Condvar,
}

#[derive(Debug, Default)]
struct Captured {
    bytes: Vec<u8>,
    writers: usize,
}

/// Counts as a writer of the capture until it is dropped.
pub(crate) struct CaptureWriter(Arc<Capture>);

impl Drop for CaptureWriter {
    fn drop(&mut self) {
        self.0.lock().writers -= 1;
        self.0.closed.notify_all();
    }
}

impl Capture {
    fn lock(&self) -> MutexGuard<'_, Captured> {
        self.state.lock().unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn write(&self, bytes: &[u8]) {
        self.lock().bytes.extend_from_slice(bytes);
    }

    pub(crate) fn writer(self: &Arc<Self>) -> CaptureWriter {
        self.lock().writers += 1;
        CaptureWriter(Arc::clone(self))
    }

    /// The whole output, once every writer has closed its end or `stop` says not to wait for them.
    pub(crate) fn finish(&self, stop: impl Fn() -> bool) -> Vec<u8> {
        const LOOK_UP: Duration = Duration::from_millis(50);
        let mut state = self.lock();
        while state.writers > 0 && !stop() {
            (state, _) = self
                .closed
                .wait_timeout(state, LOOK_UP)
                .unwrap_or_else(PoisonError::into_inner);
        }
        std::mem::take(&mut state.bytes)
    }
}

impl Endpoint {
    pub fn buffer() -> (Self, Arc<Capture>) {
        let buf = Arc::new(Capture::default());
        (Self::Buffer(Arc::clone(&buf)), buf)
    }

    pub fn rpc(stream: Stream, tx: Sender<Chunk>) -> Self {
        Self::Rpc(Arc::new(RpcOut { stream, tx }))
    }

    pub fn same(&self, other: &Endpoint) -> bool {
        match (self, other) {
            (Self::Closed, Self::Closed) | (Self::Null, Self::Null) => true,
            (Self::Tty(a), Self::Tty(b)) => a == b,
            (Self::Rpc(a), Self::Rpc(b)) => Arc::ptr_eq(a, b),
            (Self::Buffer(a), Self::Buffer(b)) => Arc::ptr_eq(a, b),
            (Self::File(a), Self::File(b)) => Arc::ptr_eq(a, b),
            (Self::Bytes(a), Self::Bytes(b)) => Arc::ptr_eq(a, b),
            _ => false,
        }
    }

    pub fn raw(&self) -> Option<RawFd> {
        match self {
            Self::File(open) => Some(open.as_raw_fd()),
            Self::Tty(stream) => Some(stream.fd() as RawFd),
            _ => None,
        }
    }

    pub(crate) fn is_file(&self, fd: &Weak<OwnedFd>) -> bool {
        matches!(self, Self::File(open) if std::ptr::eq(Arc::as_ptr(open), fd.as_ptr()))
    }

    fn lives_only_for_one_run(&self) -> bool {
        matches!(self, Self::Rpc(_) | Self::Buffer(_))
    }
}

pub(crate) fn write_offset(fd: RawFd, size: i64) -> i64 {
    let appends = fcntl(fd, FcntlArg::F_GETFL)
        .is_ok_and(|flags| OFlag::from_bits_truncate(flags).contains(OFlag::O_APPEND));
    if appends {
        size
    } else {
        lseek(fd, 0, Whence::SeekCur).unwrap_or(size)
    }
}

#[derive(Debug)]
struct FaultState {
    signal: AtomicI32,
    failure: Mutex<Option<String>>,
    file_limit: AtomicU64,
}

impl Default for FaultState {
    fn default() -> Self {
        Self {
            signal: AtomicI32::new(0),
            failure: Mutex::new(None),
            file_limit: AtomicU64::new(u64::MAX),
        }
    }
}

#[derive(Debug, Clone, Default)]
pub struct WriteFaults(Arc<FaultState>);

impl WriteFaults {
    pub fn raise(&self, err: &std::io::Error) -> bool {
        let signal = match err.kind() {
            std::io::ErrorKind::BrokenPipe => nix::libc::SIGPIPE,
            std::io::ErrorKind::FileTooLarge => nix::libc::SIGXFSZ,
            _ => return false,
        };
        self.0.signal.store(signal, Ordering::Release);
        true
    }

    pub fn set_file_limit(&self, bytes: u64) {
        self.0.file_limit.store(bytes, Ordering::Release);
    }

    pub fn room_in(&self, fd: BorrowedFd<'_>) -> usize {
        let limit = self.0.file_limit.load(Ordering::Acquire);
        if limit == u64::MAX {
            return usize::MAX;
        }
        let fd = fd.as_raw_fd();
        let size = match fstat(fd) {
            Ok(stat) if stat.st_mode & SFlag::S_IFMT.bits() == SFlag::S_IFREG.bits() => {
                stat.st_size
            }
            _ => return usize::MAX,
        };
        let at = write_offset(fd, size);
        usize::try_from(limit.saturating_sub(at.unsigned_abs())).unwrap_or(usize::MAX)
    }

    pub fn record(&self, err: &std::io::Error) {
        if self.raise(err) {
            return;
        }
        let text = err.to_string();
        let why = text
            .rsplit_once(" (os error ")
            .map_or(text.as_str(), |(head, _)| head)
            .to_string();
        self.0
            .failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .get_or_insert(why);
    }

    pub fn take_signal(&self) -> Option<Status> {
        if self.0.signal.load(Ordering::Relaxed) == 0 {
            return None;
        }
        let signal = self.0.signal.swap(0, Ordering::AcqRel);
        (signal != 0).then(|| Status::signaled(signal))
    }

    pub fn take_failure(&self) -> Option<String> {
        self.0
            .failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub fn clear(&self) {
        self.take_signal();
        self.take_failure();
    }
}

#[derive(Debug, Clone, Default)]
pub struct Fds(Vec<(u32, Endpoint)>, WriteFaults, bool);

impl Fds {
    pub fn faults(&self) -> &WriteFaults {
        &self.1
    }

    pub fn discards_output(&self) -> bool {
        if matches!(self.get(1), Some(Endpoint::Null)) {
            return true;
        }
        let Some(raw) = self.get(1).and_then(Endpoint::raw) else {
            return false;
        };
        let null = nix::sys::stat::stat("/dev/null").map(|s| s.st_rdev);
        fstat(raw).is_ok_and(|out| {
            out.st_mode & SFlag::S_IFMT.bits() == SFlag::S_IFCHR.bits() && Ok(out.st_rdev) == null
        })
    }

    pub fn wants_text(&self) -> bool {
        self.2
    }

    pub fn want_text(&mut self, text: bool) {
        self.2 = text;
    }

    pub fn get(&self, fd: u32) -> Option<&Endpoint> {
        self.0.iter().find(|(n, _)| *n == fd).map(|(_, e)| e)
    }

    pub fn set(&mut self, fd: u32, endpoint: Endpoint) {
        match self.0.iter_mut().find(|(n, _)| *n == fd) {
            Some((_, slot)) => *slot = endpoint,
            None => self.0.push((fd, endpoint)),
        }
    }

    pub fn close(&mut self, fd: u32) {
        if fd < 3 {
            self.set(fd, Endpoint::Closed);
        } else {
            self.0.retain(|(n, _)| *n != fd);
        }
    }

    pub(crate) fn close_where(&mut self, over: impl Fn(u32, &Endpoint) -> bool) {
        self.0.retain(|(n, endpoint)| !over(*n, endpoint));
    }

    pub fn iter(&self) -> impl Iterator<Item = (u32, &Endpoint)> {
        self.0.iter().map(|(n, e)| (*n, e))
    }

    pub fn is_open(&self, fd: u32) -> bool {
        !matches!(self.get(fd), None | Some(Endpoint::Closed))
    }

    pub fn install_base(&mut self, base: [Endpoint; 3]) {
        for (fd, endpoint) in (0u32..).zip(base) {
            if self.get(fd).is_none() {
                self.set(fd, endpoint);
            }
        }
    }

    pub fn drop_files(&mut self) {
        self.0.retain(|(_, e)| !matches!(e, Endpoint::File(_)));
    }

    pub fn retire_run(&mut self) {
        self.0.retain(|(n, e)| {
            !e.lives_only_for_one_run() && !matches!(e, Endpoint::Tty(s) if s.fd() == *n)
        });
    }
}

pub fn decimal(n: i64, buf: &mut [u8; 20]) -> &str {
    let mut at = buf.len();
    let mut rest = n.unsigned_abs();
    loop {
        at -= 1;
        buf[at] = b'0' + (rest % 10) as u8;
        rest /= 10;
        if rest == 0 {
            break;
        }
    }
    if n < 0 {
        at -= 1;
        buf[at] = b'-';
    }
    std::str::from_utf8(&buf[at..]).unwrap_or_default()
}

#[cfg(test)]
#[path = "../../tests/unit/state/io.rs"]
mod decimal_tests;

pub fn own_stdin() -> std::io::Result<std::fs::File> {
    let fd = std::io::stdin().as_fd().try_clone_to_owned()?;
    Ok(fd.into())
}
