use std::fs::{File, OpenOptions};
use std::os::fd::OwnedFd;
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;
use std::sync::Arc;

use shell_kernel::{ByteSource, Endpoint, Fds, Session};
use shell_syntax::ast::{RedirectKind, Redirection};
use shell_value::StructuredDiagnostic;

use crate::expand::{ExpandError, Expander};
use crate::pipeline::Ctx;

fn redir_error(redir: &Redirection, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new("E_REDIR", message, Some(redir.span), None)
}

fn file_endpoint(file: File) -> Endpoint {
    Endpoint::File(Arc::new(OwnedFd::from(file)))
}

fn device(path: &str, fds: &Fds) -> Option<Endpoint> {
    let fd = match path {
        "/dev/stdin" => 0,
        "/dev/stdout" => 1,
        "/dev/stderr" => 2,
        other => other.strip_prefix("/dev/fd/")?.parse().ok()?,
    };
    fds.get(fd).cloned()
}

fn open(
    session: &mut Session,
    redir: &Redirection,
    path: &str,
    kind: RedirectKind,
) -> Result<File, StructuredDiagnostic> {
    let path: PathBuf = session.cwd.join(path);
    let mut options = OpenOptions::new();
    match kind {
        RedirectKind::Read => {
            options.read(true);
        }
        RedirectKind::ReadWrite => {
            options.read(true).write(true).create(true).mode(0o644);
        }
        RedirectKind::Append | RedirectKind::AppendBoth => {
            options.append(true).create(true).mode(0o644);
        }
        _ => {
            options.write(true).create(true).truncate(true).mode(0o644);
        }
    }
    let writes = kind != RedirectKind::Read;
    if writes {
        session.record_output_target(&path);
    }
    let file = options
        .open(&path)
        .map_err(|e| redir_error(redir, format!("{}: {e}", path.display())))?;
    if writes {
        session.record_mutation(path.to_string_lossy().to_string());
    }
    Ok(file)
}

pub(crate) enum RedirectError {
    Open(StructuredDiagnostic),
    Expand(ExpandError),
}

impl From<StructuredDiagnostic> for RedirectError {
    fn from(diag: StructuredDiagnostic) -> Self {
        Self::Open(diag)
    }
}

fn expand_failure(redir: &Redirection, mut err: ExpandError) -> RedirectError {
    err.diag.span = err.diag.span.or(Some(redir.span));
    RedirectError::Expand(err)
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
) -> Result<(), RedirectError> {
    for redir in redirs {
        let fd = redir.fd.unwrap_or_else(|| redir.kind.default_fd());
        let target = {
            Expander::new(session, ctx)
                .string(&redir.target)
                .map_err(|e| expand_failure(redir, e))?
        };
        match redir.kind {
            RedirectKind::HereDoc => {
                fds.set(fd, Endpoint::Bytes(ByteSource::new(target.into_bytes())));
            }
            RedirectKind::HereString => {
                let mut bytes = target.into_bytes();
                bytes.push(b'\n');
                fds.set(fd, Endpoint::Bytes(ByteSource::new(bytes)));
            }
            RedirectKind::DupRead | RedirectKind::DupWrite => {
                dup(session, fds, redir, fd, &target)?;
            }
            RedirectKind::WriteBoth | RedirectKind::AppendBoth => {
                let endpoint = match device(&target, fds) {
                    Some(endpoint) => endpoint,
                    None => file_endpoint(open(session, redir, &target, redir.kind)?),
                };
                fds.set(1, endpoint.clone());
                fds.set(2, endpoint);
            }
            kind => {
                let endpoint = match device(&target, fds) {
                    Some(endpoint) => endpoint,
                    None => file_endpoint(open(session, redir, &target, kind)?),
                };
                fds.set(fd, endpoint);
            }
        }
    }
    Ok(())
}

fn dup(
    session: &mut Session,
    fds: &mut Fds,
    redir: &Redirection,
    fd: u32,
    target: &str,
) -> Result<(), StructuredDiagnostic> {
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
            let file = open(session, redir, target, RedirectKind::Write)?;
            let endpoint = file_endpoint(file);
            fds.set(1, endpoint.clone());
            fds.set(2, endpoint);
            return Ok(());
        }
        return Err(redir_error(redir, format!("{target}: ambiguous redirect")));
    };
    let Some(endpoint) = fds.get(source).filter(|e| !matches!(e, Endpoint::Closed)) else {
        return Err(redir_error(redir, format!("{source}: Bad file descriptor")));
    };
    let endpoint = endpoint.clone();
    fds.set(fd, endpoint);
    if moves && source != fd {
        fds.close(source);
    }
    Ok(())
}
