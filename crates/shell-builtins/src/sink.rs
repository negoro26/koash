use std::io::{self, IsTerminal, Write};
use std::os::fd::AsFd;
use std::sync::mpsc::SyncSender;

use shell_kernel::{Chunk, Endpoint, Fds, Stream};
use shell_surface::{SurfaceMode, render_surface, terminal_width};
use shell_value::{StructuredDiagnostic, Value};

#[derive(Clone)]
pub struct Sink {
    fds: [Endpoint; 3],
    mode: SurfaceMode,
}

fn bad_fd() -> io::Error {
    io::Error::from_raw_os_error(nix::libc::EBADF)
}

pub(crate) fn write_endpoint(endpoint: &Endpoint, bytes: Vec<u8>) -> io::Result<()> {
    match endpoint {
        Endpoint::Tty(Stream::Out) => {
            let mut out = io::stdout().lock();
            out.write_all(&bytes)?;
            out.flush()
        }
        Endpoint::Tty(Stream::Err) => io::stderr().lock().write_all(&bytes),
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
        Endpoint::File(fd) => {
            let mut rest = &bytes[..];
            while !rest.is_empty() {
                match nix::unistd::write(fd.as_fd(), rest) {
                    Ok(n) => rest = &rest[n..],
                    Err(nix::errno::Errno::EINTR) => {}
                    Err(e) => return Err(io::Error::from(e)),
                }
            }
            Ok(())
        }
        Endpoint::Null => Ok(()),
        Endpoint::Closed | Endpoint::Bytes(_) | Endpoint::Tty(Stream::In) => Err(bad_fd()),
    }
}

impl Sink {
    pub fn tty(mode: SurfaceMode) -> Self {
        Self {
            fds: [
                Endpoint::Tty(Stream::In),
                Endpoint::Tty(Stream::Out),
                Endpoint::Tty(Stream::Err),
            ],
            mode,
        }
    }

    pub fn capture(tx: SyncSender<Chunk>) -> Self {
        Self {
            fds: [
                Endpoint::Null,
                Endpoint::rpc(Stream::Out, tx.clone()),
                Endpoint::rpc(Stream::Err, tx),
            ],
            mode: SurfaceMode::Plain,
        }
    }

    pub(crate) fn from_fds(fds: &Fds, mode: SurfaceMode) -> Self {
        let get = |fd| fds.get(fd).cloned().unwrap_or(Endpoint::Closed);
        Self {
            fds: [get(0), get(1), get(2)],
            mode,
        }
    }

    pub fn mode(&self) -> SurfaceMode {
        self.mode
    }

    pub fn base(&self) -> [Endpoint; 3] {
        self.fds.clone()
    }

    pub fn emit(&self, value: Value, columns: Option<&str>) {
        let out = &self.fds[1];
        match out {
            Endpoint::Tty(Stream::Out)
                if self.mode == SurfaceMode::TernSurfaceProtocol || io::stdout().is_terminal() =>
            {
                let mut stdout = io::stdout().lock();
                render_surface(value, &mut stdout, self.mode, terminal_width(columns));
            }
            Endpoint::Rpc(rpc) => match value {
                Value::Empty => {}
                Value::Bytes(bytes) => {
                    let chunk = match rpc.stream {
                        Stream::Err => Chunk::Stderr(bytes),
                        _ => Chunk::Stdout(bytes),
                    };
                    let _ = rpc.tx.send(chunk);
                }
                Value::Batch(batch) => {
                    let _ = rpc.tx.send(Chunk::Batch(batch));
                }
            },
            other => {
                let bytes = value.into_text_bytes();
                if !bytes.is_empty() {
                    let _ = write_endpoint(other, bytes);
                }
            }
        }
    }

    pub fn stdout(&self, bytes: Vec<u8>) {
        let _ = write_endpoint(&self.fds[1], bytes);
    }

    pub fn stderr(&self, bytes: Vec<u8>) {
        let _ = write_endpoint(&self.fds[2], bytes);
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

pub fn diag_status(diag: &StructuredDiagnostic) -> i32 {
    match diag.code.as_str() {
        "E_ARGS" => 2,
        "E_KILLED" => 124,
        _ => 1,
    }
}

pub fn is_status_only(diag: &StructuredDiagnostic) -> bool {
    diag.code == "E_READ_EOF"
}
