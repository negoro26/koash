use std::os::fd::OwnedFd;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;
use std::sync::{Arc, Mutex, MutexGuard};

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
    Buffer(Arc<Mutex<Vec<u8>>>),
    File(Arc<OwnedFd>),
    Bytes(Arc<ByteSource>),
}

impl Endpoint {
    pub fn buffer() -> (Self, Arc<Mutex<Vec<u8>>>) {
        let buf = Arc::new(Mutex::new(Vec::new()));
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

    fn lives_only_for_one_run(&self) -> bool {
        matches!(self, Self::Rpc(_) | Self::Buffer(_))
    }
}

#[derive(Debug, Default)]
struct FaultState {
    broken_pipe: AtomicBool,
    failure: Mutex<Option<String>>,
}

#[derive(Debug, Clone, Default)]
pub struct WriteFaults(Arc<FaultState>);

impl WriteFaults {
    pub fn raise_broken_pipe(&self) {
        self.0.broken_pipe.store(true, Ordering::Release);
    }

    pub fn record(&self, err: &std::io::Error) {
        if err.kind() == std::io::ErrorKind::BrokenPipe {
            self.raise_broken_pipe();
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

    pub fn take_broken_pipe(&self) -> bool {
        if !self.0.broken_pipe.load(Ordering::Relaxed) {
            return false;
        }
        self.0.broken_pipe.swap(false, Ordering::AcqRel)
    }

    pub fn take_failure(&self) -> Option<String> {
        self.0
            .failure
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
            .take()
    }

    pub fn clear(&self) {
        self.take_broken_pipe();
        self.take_failure();
    }
}

#[derive(Debug, Clone, Default)]
pub struct Fds(Vec<(u32, Endpoint)>, WriteFaults, bool);

impl Fds {
    pub fn faults(&self) -> &WriteFaults {
        &self.1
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
mod decimal_tests {
    use super::decimal;

    #[test]
    fn matches_display_at_the_edges() {
        for n in [0, 1, -1, 9, 10, -10, 12345, i64::MAX, i64::MIN] {
            assert_eq!(decimal(n, &mut [0; 20]), n.to_string());
        }
    }
}
