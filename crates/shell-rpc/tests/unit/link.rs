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
