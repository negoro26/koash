use std::io::{self, IoSlice, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;

use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
use serde::{Deserialize, Serialize};

use crate::protocol::CeilingText;

const MAX_ORDER: usize = 512 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Order {
    Channel,
    ConfineHelper,
    Birth {
        sid: String,
        line: String,
        idle_secs: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        floor: Option<CeilingText>,
    },
    Adopt {
        sid: String,
        line: String,
        idle_secs: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        ceiling: Option<CeilingText>,
    },
    Handoff {
        token: String,
    },
    Revoke {
        token: String,
    },
    Orphaned,
}

pub(crate) fn send(
    socket: &UnixStream,
    order: &Order,
    descriptor: Option<BorrowedFd<'_>>,
) -> io::Result<()> {
    send_within(socket, order, descriptor, MAX_ORDER)
}

fn send_within(
    socket: &UnixStream,
    order: &Order,
    descriptor: Option<BorrowedFd<'_>>,
    limit: usize,
) -> io::Result<()> {
    let body = serde_json::to_vec(order).map_err(io::Error::other)?;
    if body.len() > limit {
        return Err(io::Error::other("order too large"));
    }
    let header = (body.len() as u32).to_le_bytes();
    let fds = descriptor.map(|fd| [fd.as_raw_fd()]);
    let rights = fds.as_ref().map(|fds| ControlMessage::ScmRights(fds));
    let sent = sendmsg::<()>(
        socket.as_raw_fd(),
        &[IoSlice::new(&header), IoSlice::new(&body)],
        rights.as_slice(),
        MsgFlags::empty(),
        None,
    )?;
    finish_send(socket, sent, &header, &body)
}

fn finish_send(mut socket: impl Write, sent: usize, header: &[u8], body: &[u8]) -> io::Result<()> {
    if sent < header.len() {
        socket.write_all(&header[sent..])?;
        socket.write_all(body)
    } else {
        socket.write_all(&body[sent - header.len()..])
    }
}

pub(crate) fn receive(socket: &UnixStream) -> io::Result<Option<(Order, Option<OwnedFd>)>> {
    receive_within(socket, MAX_ORDER)
}

fn receive_within(
    socket: &UnixStream,
    limit: usize,
) -> io::Result<Option<(Order, Option<OwnedFd>)>> {
    let mut header = [0u8; 4];
    let (got, descriptor) = shell_core::receive_with_fd(socket, &mut header)?;
    if got == 0 {
        return Ok(None);
    }
    let mut reader = socket;
    reader.read_exact(&mut header[got..])?;
    let len = u32::from_le_bytes(header) as usize;
    if len > limit {
        return Err(io::Error::other("order too large"));
    }
    let mut body = vec![0u8; len];
    reader.read_exact(&mut body)?;
    let order = serde_json::from_slice(&body).map_err(io::Error::other)?;
    Ok(Some((order, descriptor)))
}

pub(crate) fn reply(socket: &UnixStream, line: &[u8]) -> io::Result<()> {
    let mut socket = socket;
    socket.write_all(line)
}

#[cfg(test)]
#[path = "../tests/unit/link.rs"]
mod tests;
