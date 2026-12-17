use std::io::{self, Read};
use std::os::fd::{AsFd, OwnedFd};
use std::process::Stdio;
use std::sync::Arc;

use shell_kernel::{ChildGroup, Endpoint, ExternalSpec, Session, Stream, spawn_external};
use shell_syntax::Span;
use shell_value::{Code, StructuredDiagnostic};

use crate::detach::{self, STATE_FD};
use crate::pipeline::Ctx;
use crate::sink::write_endpoint;

fn failure(what: &str, e: &dyn std::fmt::Display) -> StructuredDiagnostic {
    StructuredDiagnostic::new(Code::Procsubst, format!("{what}: {e}"), None, None)
}

fn drain(endpoint: Endpoint, reader: io::PipeReader) {
    std::thread::spawn(move || {
        let mut reader = reader;
        let mut buf = vec![0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    let _ = write_endpoint(&endpoint, buf[..n].to_vec());
                }
                Err(e) if e.kind() == io::ErrorKind::Interrupted => {}
                Err(_) => break,
            }
        }
    });
}

fn child_stdio(endpoint: Option<&Endpoint>) -> io::Result<Stdio> {
    Ok(match endpoint {
        Some(Endpoint::Tty(Stream::Out)) => Stdio::from(io::stdout().as_fd().try_clone_to_owned()?),
        Some(Endpoint::Tty(Stream::Err)) => Stdio::from(io::stderr().as_fd().try_clone_to_owned()?),
        Some(Endpoint::File(fd)) => Stdio::from(fd.try_clone()?),
        Some(endpoint @ (Endpoint::Rpc(_) | Endpoint::Buffer(_))) => {
            let (reader, writer) = io::pipe()?;
            drain(endpoint.clone(), reader);
            Stdio::from(OwnedFd::from(writer))
        }
        _ => Stdio::null(),
    })
}

fn register(session: &mut Session, kept: &OwnedFd) -> io::Result<u32> {
    let mut parked = Vec::new();
    loop {
        let copy = kept.try_clone()?;
        let number = u32::try_from(std::os::fd::AsRawFd::as_raw_fd(&copy)).unwrap_or(0);
        if number > 2 && number != STATE_FD as u32 && session.fds.get(number).is_none() {
            session.fds.set(number, Endpoint::File(Arc::new(copy)));
            session.procsubst.push(number);
            return Ok(number);
        }
        parked.push(copy);
    }
}

pub(crate) fn spawn(
    session: &mut Session,
    ctx: &Ctx<'_>,
    output: bool,
    span: Span,
) -> Result<String, StructuredDiagnostic> {
    let whole = span.slice(ctx.source);
    let body = whole
        .get(2..)
        .and_then(|rest| rest.strip_suffix(')'))
        .ok_or_else(|| failure("process substitution", &"malformed body"))?;
    let (argv, state) = detach::handoff(session, ctx, body.to_string())?;
    let (reader, writer) = io::pipe().map_err(|e| failure("pipe", &e))?;
    let (reader, writer) = (OwnedFd::from(reader), OwnedFd::from(writer));
    let io_err = |e: io::Error| failure("process substitution", &e);
    let (stdin, stdout, kept) = if output {
        let stdout = child_stdio(session.fds.get(1)).map_err(io_err)?;
        (Stdio::from(reader), stdout, writer)
    } else {
        (Stdio::null(), Stdio::from(writer), reader)
    };
    let stderr = child_stdio(session.fds.get(2)).map_err(io_err)?;
    let spec = ExternalSpec {
        argv: &argv,
        env: &[],
        stdin,
        stdout,
        stderr,
        extra_fds: vec![(STATE_FD, state)],
        group: ChildGroup::Shared,
        claim_terminal: false,
        koa_child: true,
    };
    let mut child = spawn_external(session, spec).map_err(|e| e.diag)?;
    std::thread::spawn(move || {
        let _ = child.wait();
    });
    session.mark_opaque(body.to_string());
    let number = register(session, &kept).map_err(io_err)?;
    Ok(format!("/dev/fd/{number}"))
}
