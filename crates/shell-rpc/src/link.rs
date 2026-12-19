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
mod tests {
    use std::os::fd::AsFd;

    use super::*;

    fn birth(line: String) -> Order {
        Order::Birth {
            sid: "s".to_string(),
            line,
            idle_secs: 900,
            floor: None,
        }
    }

    #[test]
    fn a_partly_sent_header_or_body_is_finished_from_where_it_stopped() {
        let (header, body) = (*b"HEAD", *b"0123456789");
        for sent in 0..header.len() + body.len() {
            let mut rest = Vec::new();
            finish_send(&mut rest, sent, &header, &body).unwrap();
            let whole = [header.as_slice(), body.as_slice()].concat();
            assert_eq!(rest, whole[sent..], "after {sent} bytes");
        }
    }

    #[test]
    fn an_order_larger_than_the_sender_allows_is_refused_before_it_is_sent() {
        let (near, far) = UnixStream::pair().unwrap();
        let refused = send_within(&near, &birth("x".repeat(2048)), None, 1024).unwrap_err();
        assert!(refused.to_string().contains("too large"), "{refused}");
        drop(near);
        assert!(receive(&far).unwrap().is_none());
    }

    #[test]
    fn an_order_larger_than_the_receiver_allows_is_refused_not_allocated() {
        let (near, far) = UnixStream::pair().unwrap();
        send_within(&near, &birth("x".repeat(2048)), None, 4096).unwrap();
        let refused = receive_within(&far, 1024).unwrap_err();
        assert!(refused.to_string().contains("too large"), "{refused}");
    }

    #[test]
    fn an_order_far_bigger_than_the_socket_buffer_arrives_whole_with_its_descriptor() {
        let (near, far) = UnixStream::pair().unwrap();
        let (kept, passed) = UnixStream::pair().unwrap();
        let body = "y".repeat(8 * 1024 * 1024);
        let sent = body.clone();
        let sender = std::thread::spawn(move || {
            send(&near, &birth(sent), Some(passed.as_fd())).unwrap();
        });
        let (order, descriptor) = receive(&far).unwrap().unwrap();
        sender.join().unwrap();
        let Order::Birth { line, .. } = order else {
            panic!("another order arrived");
        };
        assert_eq!(line.len(), body.len());
        let received = UnixStream::from(descriptor.unwrap());
        (&received).write_all(b"ping").unwrap();
        let mut echoed = [0u8; 4];
        let mut kept = kept;
        Read::read_exact(&mut kept, &mut echoed).unwrap();
        assert_eq!(&echoed, b"ping");
    }
}
