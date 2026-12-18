use std::fs::OpenOptions;
use std::os::fd::OwnedFd;
use std::sync::Arc;

use nix::fcntl::OFlag;
use shell_kernel::{ByteSource, Endpoint, Fds, Session};
use shell_syntax::ast::{RedirectKind, Redirection};
use shell_value::{Code, StructuredDiagnostic};

use crate::expand::{ExpandError, Expander};
use crate::pipeline::Ctx;

fn error(redir: &Redirection, message: impl Into<String>) -> ExpandError {
    StructuredDiagnostic::new(Code::Redir, message, Some(redir.span), None).into()
}

#[expect(
    clippy::disallowed_methods,
    reason = "the unconfined branch only opens for reading; read access is not governed by write confinement"
)]
fn endpoint(
    session: &mut Session,
    fds: &Fds,
    redir: &Redirection,
    path: &str,
    kind: RedirectKind,
) -> Result<Endpoint, ExpandError> {
    let device = match path {
        "/dev/stdin" => Some(0),
        "/dev/stdout" => Some(1),
        "/dev/stderr" => Some(2),
        other => other.strip_prefix("/dev/fd/").and_then(|n| n.parse().ok()),
    };
    if let Some(endpoint) = device.and_then(|fd| fds.get(fd)) {
        return Ok(endpoint.clone());
    }
    let named = path;
    let path = session.cwd.join(path);
    if session.options.noclobber
        && matches!(kind, RedirectKind::Write | RedirectKind::WriteBoth)
        && std::fs::metadata(&path).is_ok_and(|meta| meta.is_file())
    {
        return Err(error(
            redir,
            format!("{named}: cannot overwrite existing file"),
        ));
    }
    let mode = session.creation_mode(0o666);
    let writes = kind != RedirectKind::Read;
    let file = if writes {
        let place = session.gate()?.at(&path)?;
        session.record_output_target(&path);
        let flags = match kind {
            RedirectKind::ReadWrite => OFlag::O_RDWR | OFlag::O_CREAT,
            RedirectKind::Append | RedirectKind::AppendBoth => {
                OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_APPEND
            }
            _ => OFlag::O_WRONLY | OFlag::O_CREAT | OFlag::O_TRUNC,
        };
        place.open(flags, mode)
    } else {
        OpenOptions::new().read(true).open(&path)
    }
    .map_err(|e| error(redir, format!("{}: {e}", path.display())))?;
    if writes {
        session.record_mutation(path.to_string_lossy().to_string());
    } else {
        session.record_read(&path);
    }
    Ok(Endpoint::File(Arc::new(OwnedFd::from(file))))
}

pub fn writes_file(redir: &Redirection) -> bool {
    matches!(
        redir.kind,
        RedirectKind::Write
            | RedirectKind::Append
            | RedirectKind::Clobber
            | RedirectKind::ReadWrite
            | RedirectKind::WriteBoth
            | RedirectKind::AppendBoth
    )
}

pub(crate) fn apply(
    session: &mut Session,
    ctx: &Ctx<'_>,
    fds: &mut Fds,
    redirs: &[Redirection],
) -> Result<(), ExpandError> {
    for redir in redirs {
        let fd = redir.fd.unwrap_or_else(|| redir.kind.default_fd());
        let mut expander = Expander::new(session, ctx);
        let expanded = match redir.kind {
            RedirectKind::HereDoc
            | RedirectKind::HereString
            | RedirectKind::DupRead
            | RedirectKind::DupWrite => expander.string(&redir.target),
            _ => expander
                .words(std::slice::from_ref(&redir.target))
                .and_then(|fields| match <[String; 1]>::try_from(fields) {
                    Ok([only]) => Ok(only),
                    Err(_) => Err(error(
                        redir,
                        format!(
                            "{}: ambiguous redirect",
                            redir.target.span.slice(ctx.source)
                        ),
                    )),
                }),
        };
        let mut target = expanded.map_err(|mut err| {
            err.diag.span = err.diag.span.or(Some(redir.span));
            err
        })?;
        match redir.kind {
            RedirectKind::HereDoc | RedirectKind::HereString => {
                if redir.kind == RedirectKind::HereString {
                    target.push('\n');
                }
                fds.set(fd, Endpoint::Bytes(ByteSource::new(target.into_bytes())));
            }
            RedirectKind::DupRead | RedirectKind::DupWrite => {
                dup(session, fds, redir, fd, &target)?
            }
            RedirectKind::WriteBoth | RedirectKind::AppendBoth => {
                both(session, fds, redir, &target, redir.kind)?;
            }
            kind => {
                let endpoint = endpoint(session, fds, redir, &target, kind)?;
                fds.set(fd, endpoint);
            }
        }
    }
    Ok(())
}

fn both(
    session: &mut Session,
    fds: &mut Fds,
    redir: &Redirection,
    path: &str,
    kind: RedirectKind,
) -> Result<(), ExpandError> {
    let endpoint = endpoint(session, fds, redir, path, kind)?;
    fds.set(1, endpoint.clone());
    fds.set(2, endpoint);
    Ok(())
}

fn dup(
    session: &mut Session,
    fds: &mut Fds,
    redir: &Redirection,
    fd: u32,
    target: &str,
) -> Result<(), ExpandError> {
    if target == "-" {
        fds.close(fd);
        return Ok(());
    }
    let (digits, moves) = match target.strip_suffix('-') {
        Some(rest) => (rest, true),
        None => (target, false),
    };
    let Ok(source) = digits.parse::<u32>() else {
        if redir.kind == RedirectKind::DupWrite && redir.fd.is_none() && !target.is_empty() {
            return both(session, fds, redir, target, RedirectKind::Write);
        }
        return Err(error(redir, format!("{target}: ambiguous redirect")));
    };
    let Some(endpoint) = fds.get(source).filter(|e| !matches!(e, Endpoint::Closed)) else {
        return Err(error(redir, format!("{source}: Bad file descriptor")));
    };
    let endpoint = endpoint.clone();
    fds.set(fd, endpoint);
    if moves && source != fd {
        fds.close(source);
    }
    Ok(())
}
