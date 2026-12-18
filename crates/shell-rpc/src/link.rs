use std::io::{self, IoSlice, Read, Write};
use std::os::fd::{AsRawFd, BorrowedFd, OwnedFd};
use std::os::unix::net::UnixStream;

use nix::sys::socket::{ControlMessage, MsgFlags, sendmsg};
use serde::{Deserialize, Serialize};

use crate::protocol::RpcRequest;

const MAX_ORDER: usize = 512 * 1024 * 1024;

#[derive(Debug, Serialize, Deserialize)]
#[serde(tag = "op", rename_all = "snake_case")]
pub(crate) enum Order {
    Channel,
    Janitor,
    Birth {
        sid: String,
        request: RpcRequest,
    },
    Adopt {
        sid: String,
        request: RpcRequest,
        image: serde_json::Value,
    },
    Image {
        id: Option<serde_json::Value>,
        sid: String,
        isolated: bool,
    },
    Orphaned,
}

pub(crate) fn send(
    socket: &UnixStream,
    order: &Order,
    descriptor: Option<BorrowedFd<'_>>,
) -> io::Result<()> {
    let body = serde_json::to_vec(order).map_err(io::Error::other)?;
    let len = u32::try_from(body.len()).map_err(|_| io::Error::other("order too large"))?;
    let header = len.to_le_bytes();
    let fds = descriptor.map(|fd| [fd.as_raw_fd()]);
    let rights = fds.as_ref().map(|fds| ControlMessage::ScmRights(fds));
    let sent = sendmsg::<()>(
        socket.as_raw_fd(),
        &[IoSlice::new(&header), IoSlice::new(&body)],
        rights.as_slice(),
        MsgFlags::empty(),
        None,
    )?;
    let sent = sent.saturating_sub(header.len());
    if sent < body.len() {
        let mut socket = socket;
        socket.write_all(&body[sent..])?;
    }
    Ok(())
}

pub(crate) fn receive(socket: &UnixStream) -> io::Result<Option<(Order, Option<OwnedFd>)>> {
    let mut header = [0u8; 4];
    let (got, descriptor) = shell_kernel::receive_with_fd(socket, &mut header)?;
    if got == 0 {
        return Ok(None);
    }
    let mut reader = socket;
    reader.read_exact(&mut header[got..])?;
    let len = u32::from_le_bytes(header) as usize;
    if len > MAX_ORDER {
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
