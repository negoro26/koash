use std::collections::HashMap;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::sync::{Condvar, Mutex, PoisonError};
use std::time::Duration;

use serde::{Deserialize, Serialize};
use shell_core::ForkImage;
use shell_core::value::{Code, StructuredDiagnostic};

use crate::protocol::diag;

pub(crate) const MAX_FORK_IMAGE: usize = 128 * 1024 * 1024;
const TOKEN_WAIT: Duration = Duration::from_secs(10);
pub(crate) const MAX_OUTSTANDING: usize = 64;
const MAX_HELD: usize = 2 * MAX_OUTSTANDING;

#[derive(Default)]
pub(crate) struct Handoffs {
    pipes: Mutex<HashMap<String, UnixStream>>,
    arrived: Condvar,
}

impl Handoffs {
    pub(crate) fn put(&self, token: String, pipe: UnixStream) {
        let mut held = self.pipes.lock().unwrap_or_else(PoisonError::into_inner);
        if held.len() < MAX_HELD {
            held.insert(token, pipe);
        }
        self.arrived.notify_all();
    }

    pub(crate) fn revoke(&self, token: &str) {
        self.pipes
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .remove(token);
    }

    pub(crate) fn take(&self, token: &str) -> Result<UnixStream, StructuredDiagnostic> {
        let held = self.pipes.lock().unwrap_or_else(PoisonError::into_inner);
        let (mut held, _) = self
            .arrived
            .wait_timeout_while(held, TOKEN_WAIT, |pipes| !pipes.contains_key(token))
            .unwrap_or_else(PoisonError::into_inner);
        held.remove(token)
            .ok_or_else(|| diag(Code::Snapshot, "the copy's destination never arrived"))
    }
}

#[derive(Serialize)]
enum Delivery<'a> {
    Image(&'a ForkImage),
    Error(String),
}

#[derive(Deserialize)]
enum Received {
    Image(Box<ForkImage>),
    Error(String),
}

fn too_large(limit: usize) -> String {
    format!("the session is larger than the {limit} byte copy limit")
}

pub(crate) fn send(
    mut pipe: impl Write,
    copy: Result<ForkImage, StructuredDiagnostic>,
    limit: usize,
) -> Result<(), StructuredDiagnostic> {
    let body = match &copy {
        Ok(image) => serde_json::to_vec(&Delivery::Image(image))
            .map_err(|e| format!("the session cannot be copied: {e}")),
        Err(error) => Err(error.message.clone()),
    }
    .and_then(|body| {
        if body.len() > limit {
            Err(too_large(limit))
        } else {
            Ok(body)
        }
    });
    let (body, refused) = match body {
        Ok(body) => (body, None),
        Err(message) => (
            serde_json::to_vec(&Delivery::Error(message.clone())).unwrap_or_default(),
            Some(message),
        ),
    };
    pipe.write_all(&body)
        .map_err(|e| diag(Code::Snapshot, format!("the copy was cut short: {e}")))?;
    refused.map_or(Ok(()), |message| Err(diag(Code::Snapshot, message)))
}

pub(crate) fn receive(pipe: impl Read, limit: usize) -> Result<ForkImage, StructuredDiagnostic> {
    let mut body = Vec::new();
    pipe.take(limit as u64 + 1)
        .read_to_end(&mut body)
        .map_err(|e| diag(Code::Restore, format!("the copy was cut short: {e}")))?;
    if body.len() > limit {
        return Err(diag(Code::Snapshot, too_large(limit)));
    }
    match serde_json::from_slice(&body) {
        Ok(Received::Image(image)) => Ok(*image),
        Ok(Received::Error(message)) => Err(diag(Code::Snapshot, message)),
        Err(e) if body.is_empty() => Err(diag(
            Code::Snapshot,
            format!("the session ended before it sent its copy: {e}"),
        )),
        Err(e) => Err(diag(Code::Restore, e.to_string())),
    }
}

#[cfg(test)]
mod tests {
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
}
