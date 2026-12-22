use std::io::Write;
use std::os::unix::net::UnixStream;
use std::sync::mpsc;
use std::time::Duration;

use super::*;

#[test]
fn blank_lines_after_a_request_do_not_keep_it_from_being_flushed() {
    let (mut near, far) = UnixStream::pair().unwrap();
    let (seen, arrivals) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        requests(far, |arrival| {
            let _ = seen.send((arrival.blank, arrival.drained));
            ControlFlow::Continue(())
        })
    });
    near.write_all(b"alpha\n\n\n").unwrap();
    let mut last = (false, false);
    while let Ok(arrival) = arrivals.recv_timeout(Duration::from_millis(500)) {
        last = arrival;
    }
    assert!(last.1, "nothing told the caller the input had run dry");
    drop(near);
    reader.join().unwrap().unwrap();
}

#[test]
fn a_request_is_handed_on_while_the_next_one_is_still_arriving() {
    let (mut near, far) = UnixStream::pair().unwrap();
    let (seen, arrivals) = mpsc::channel();
    let reader = std::thread::spawn(move || {
        requests(far, |arrival| {
            let _ = seen.send((arrival.line.map(str::to_string).ok(), arrival.drained));
            ControlFlow::Continue(())
        })
    });
    near.write_all(b"alpha\nbet").unwrap();
    let (line, drained) = arrivals.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(line.as_deref(), Some("alpha"));
    assert!(drained, "a partial next request held the first one back");
    near.write_all(b"a\ngamma\n").unwrap();
    let (line, drained) = arrivals.recv_timeout(Duration::from_secs(5)).unwrap();
    assert_eq!(line.as_deref(), Some("beta"));
    assert!(!drained, "a whole request was already waiting");
    drop(near);
    reader.join().unwrap().unwrap();
}
