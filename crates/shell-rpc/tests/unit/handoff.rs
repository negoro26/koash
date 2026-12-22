use shell_core::Session;

use super::*;

fn image() -> ForkImage {
    Session::new(false).unwrap().fork_image(false)
}

fn pipe(
    copy: Result<ForkImage, StructuredDiagnostic>,
    send_limit: usize,
    limit: usize,
) -> (
    Result<(), StructuredDiagnostic>,
    Result<ForkImage, StructuredDiagnostic>,
) {
    let (near, far) = UnixStream::pair().unwrap();
    let sender = std::thread::spawn(move || send(near, copy, send_limit));
    let received = receive(far, limit);
    (sender.join().unwrap(), received)
}

#[test]
fn a_revoked_or_surplus_token_holds_no_pipe() {
    let handoffs = Handoffs::default();
    for n in 0..MAX_HELD + 5 {
        handoffs.put(format!("t{n}"), UnixStream::pair().unwrap().0);
    }
    assert!(handoffs.pipes.lock().unwrap().len() == MAX_HELD);
    handoffs.revoke("t0");
    assert!(!handoffs.pipes.lock().unwrap().contains_key("t0"));
    assert!(handoffs.pipes.lock().unwrap().len() == MAX_HELD - 1);
}

#[test]
fn an_image_crosses_the_pipe_whole() {
    let (sent, received) = pipe(Ok(image()), MAX_FORK_IMAGE, MAX_FORK_IMAGE);
    assert!(sent.is_ok() && received.is_ok());
}

#[test]
fn an_image_over_the_limit_is_refused_by_the_sender_with_the_limit_named() {
    let (sent, received) = pipe(Ok(image()), 64, MAX_FORK_IMAGE);
    let (sent, received) = (sent.unwrap_err(), received.err().unwrap());
    assert!(sent.message.contains("64 byte"), "{sent:?}");
    assert!(received.message.contains("64 byte"), "{received:?}");
}

#[test]
fn an_image_over_the_limit_is_refused_by_the_receiver_even_if_the_sender_did_not() {
    let (_, received) = pipe(Ok(image()), MAX_FORK_IMAGE, 64);
    assert!(received.err().unwrap().message.contains("64 byte"));
}

#[test]
fn the_senders_error_text_reaches_the_receiver() {
    let (_, received) = pipe(
        Err(diag(Code::NotFound, "gone")),
        MAX_FORK_IMAGE,
        MAX_FORK_IMAGE,
    );
    assert_eq!(received.err().unwrap().message, "gone");
}

#[test]
fn a_sender_that_ends_without_a_copy_is_an_error_not_a_hang() {
    let (near, far) = UnixStream::pair().unwrap();
    drop(near);
    let received = receive(far, MAX_FORK_IMAGE).err().unwrap();
    assert!(received.message.contains("before it sent"), "{received:?}");
}

#[test]
fn a_receiver_that_goes_away_makes_the_send_fail_and_nothing_else() {
    let (near, far) = UnixStream::pair().unwrap();
    drop(far);
    let sent = send(near, Ok(image()), MAX_FORK_IMAGE).unwrap_err();
    assert!(sent.message.contains("cut short"), "{sent:?}");
}
