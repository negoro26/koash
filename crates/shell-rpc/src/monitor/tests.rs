use std::io::{BufRead, BufReader, Write};
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use super::*;

const PATIENCE: Duration = Duration::from_secs(10);

#[derive(Clone, Default)]
struct Wire(Arc<Mutex<Vec<u8>>>);

impl Write for Wire {
    fn write(&mut self, bytes: &[u8]) -> std::io::Result<usize> {
        lock(&self.0).extend_from_slice(bytes);
        Ok(bytes.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl Wire {
    fn lines(&self) -> Vec<String> {
        String::from_utf8_lossy(&lock(&self.0))
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn until(&self, what: &str, done: impl Fn(&[String]) -> bool) -> Vec<String> {
        let end = Instant::now() + PATIENCE;
        loop {
            let lines = self.lines();
            if done(&lines) {
                return lines;
            }
            assert!(Instant::now() < end, "{what}: only {lines:.3?}");
            thread::sleep(Duration::from_millis(5));
        }
    }
}

fn conn(monitor: &Monitor) -> (Conn, Wire) {
    let wire = Wire::default();
    let client = Arc::new(Client {
        out: Mutex::new(BufWriter::new(Box::new(wire.clone()))),
        broken: AtomicBool::new(false),
    });
    let conn = Conn {
        monitor: monitor.clone(),
        client,
        sessions: HashMap::new(),
        helper: None,
    };
    (conn, wire)
}

fn send(conn: &mut Conn, line: &str) {
    conn.route(line, line.as_bytes());
    conn.flush_links();
}

fn exec_line(id: u64, sid: &str) -> String {
    format!(r#"{{"id":{id},"method":"exec","params":{{"session_id":"{sid}","command":"true"}}}}"#)
}

fn fork_line(id: u64, sid: &str) -> String {
    format!(r#"{{"id":{id},"method":"session.fork","params":{{"session_id":"{sid}"}}}}"#)
}

fn id_of(line: &str) -> Value {
    serde_json::from_str::<Value>(line).unwrap()["id"].clone()
}

fn code_of(line: &str) -> Option<String> {
    serde_json::from_str::<Value>(line).ok()?["error"]["code"]
        .as_str()
        .map(str::to_string)
}

struct Fake {
    worker: Arc<Worker>,
    orders: Receiver<String>,
}

fn fake_worker(
    monitor: &Monitor,
    sid: &str,
    parent: Option<&str>,
    channel: impl Fn(UnixStream) + Send + Sync + 'static,
) -> Fake {
    let (worker, control) = monitor
        .worker(sid.to_string(), parent.map(str::to_string))
        .unwrap();
    let (seen, orders): (Sender<String>, Receiver<String>) = mpsc::channel();
    let channel = Arc::new(channel);
    thread::spawn(move || {
        loop {
            match link::receive(&control) {
                Ok(Some((Order::Channel, Some(fd)))) => {
                    let (channel, stream) = (Arc::clone(&channel), UnixStream::from(fd));
                    thread::spawn(move || channel(stream));
                }
                Ok(Some((order, _))) => {
                    let _ = seen.send(format!("{order:?}"));
                }
                _ => {
                    let _ = seen.send("control closed".to_string());
                    return;
                }
            }
        }
    });
    assert!(monitor.settle(sid, Some(&worker)));
    Fake { worker, orders }
}

fn requests(stream: UnixStream, mut answer: impl FnMut(Value, &mut UnixStream)) {
    let mut reply = stream.try_clone().unwrap();
    for line in BufReader::new(stream).lines().map_while(Result::ok) {
        answer(
            serde_json::from_str::<Value>(&line).unwrap()["id"].clone(),
            &mut reply,
        );
    }
}

#[test]
fn a_fork_reply_that_is_not_a_result_is_an_error_and_never_reaches_the_client_raw() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    for (n, reply) in [r#"{"id":ID}"#, r#"{"id":ID,"result":null}"#]
        .into_iter()
        .enumerate()
    {
        let sid = format!("parent-{n}");
        fake_worker(&monitor, &sid, None, move |stream| {
            requests(stream, |id, out| {
                let line = reply.replace("ID", &id.to_string());
                writeln!(out, "{line}").unwrap();
            });
        });
        let (mut conn, wire) = conn(&monitor);
        send(&mut conn, &fork_line(7, &sid));
        let lines = wire.until("an error for the fork", |l| !l.is_empty());
        assert_eq!(id_of(&lines[0]), 7, "{lines:?}");
        assert_eq!(
            code_of(&lines[0]).as_deref(),
            Some("E_SNAPSHOT"),
            "{lines:?}"
        );
        assert!(
            !lines[0].contains(reply.split(',').next().unwrap_or("")),
            "{lines:?}"
        );
        conn.finish();
    }
}

#[test]
fn a_fork_that_fails_in_the_parent_relays_the_parents_error() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    fake_worker(&monitor, "parent", None, |stream| {
        requests(stream, |id, out| {
            writeln!(
                out,
                r#"{{"id":{id},"error":{{"code":"E_SNAPSHOT","message":"no"}}}}"#
            )
            .unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(3, "parent"));
    let lines = wire.until("the parent's error", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SNAPSHOT"),
        "{lines:?}"
    );
    conn.finish();
}

#[test]
fn a_reply_over_the_line_limit_ends_that_worker_and_answers_the_client() {
    let monitor = Monitor::with(4096);
    let fake = fake_worker(&monitor, "big", None, |stream| {
        requests(stream, |id, out| {
            let image = "x".repeat(64 * 1024);
            writeln!(out, r#"{{"id":{id},"result":{{"image":"{image}"}}}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(1, "big"));
    let lines = wire.until("a loss for the fork", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    assert!(lines[0].contains("byte limit"), "{lines:?}");
    let seen = fake.orders.recv_timeout(PATIENCE).unwrap();
    assert_eq!(seen, "control closed");
    conn.finish();
}

#[test]
fn a_long_stream_chunk_passes_through_whole_whatever_the_line_limit() {
    let monitor = Monitor::with(4096);
    let body = "a".repeat(3 * 1024 * 1024);
    let sent = body.clone();
    fake_worker(&monitor, "stream", None, move |stream| {
        let sent = sent.clone();
        requests(stream, move |id, out| {
            writeln!(
                out,
                r#"{{"event":"stream_chunk","id":{id},"stdout":"{sent}"}}"#
            )
            .unwrap();
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "stream"));
    let lines = wire.until("the chunk and the completion", |l| l.len() == 2);
    let chunk: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(chunk["stdout"].as_str().map(str::len), Some(body.len()));
    assert_eq!(lines[1], r#"{"event":"completed","id":1,"exit_code":0}"#);
    conn.finish();
}

#[test]
fn a_request_sent_after_the_worker_dropped_its_channel_is_answered() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    fake_worker(&monitor, "flaky", None, drop);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "flaky"));
    wire.until("the first loss", |l| l.len() == 1);
    send(&mut conn, &exec_line(2, "flaky"));
    let lines = wire.until("the second loss", |l| l.len() == 2);
    for (line, id) in lines.iter().zip([1, 2]) {
        assert_eq!(id_of(line), id, "{lines:?}");
        assert_eq!(
            code_of(line).as_deref(),
            Some("E_SESSION_LOST"),
            "{lines:?}"
        );
    }
    conn.finish();
}

#[test]
fn a_channel_the_worker_reopens_serves_the_next_request() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    let opened = Arc::new(AtomicUsize::new(0));
    fake_worker(&monitor, "reopen", None, move |stream| {
        if opened.fetch_add(1, Ordering::SeqCst) == 0 {
            return;
        }
        requests(stream, |id, out| {
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "reopen"));
    wire.until("the dropped channel's loss", |l| l.len() == 1);
    send(&mut conn, &exec_line(2, "reopen"));
    let lines = wire.until("an answer", |l| l.len() == 2);
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    assert!(lines[1].contains(r#""event":"completed""#), "{lines:?}");
    conn.finish();
}

#[test]
fn a_worker_that_is_already_gone_is_never_registered_live() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    let (worker, _control) = monitor.worker("late".to_string(), None).unwrap();
    assert!(monitor.claim("late"));
    worker.exit.mark_dead();
    assert!(!monitor.settle("late", Some(&worker)));
    assert!(monitor.lookup("late").is_none());
    assert!(monitor.claim("late"));
}

#[test]
fn retiring_a_worker_that_does_not_hold_the_entry_orphans_nobody() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    let parent = fake_worker(&monitor, "p", None, drop);
    let child = fake_worker(&monitor, "c", Some("p"), drop);
    let (stranger, _control) = monitor.worker("p".to_string(), None).unwrap();
    monitor.retire(&stranger);
    assert!(
        child
            .orders
            .recv_timeout(Duration::from_millis(300))
            .is_err()
    );
    assert!(monitor.lookup("p").is_some());
    monitor.retire(&parent.worker);
    assert_eq!(child.orders.recv_timeout(PATIENCE).unwrap(), "Orphaned");
    assert!(monitor.lookup("p").is_none());
}

#[test]
fn the_envelope_refuses_what_the_request_parser_refuses_with_the_same_words() {
    for line in [
        r#"{"id":1}"#,
        r#"{"method":5}"#,
        r#"{"method":"x","bogus":1}"#,
        r#"[]"#,
        r#"{"method":"x","params":"#,
        r#"{"method":"x","params":{]}"#,
        r#"{"id":1,"id":2,"method":"x"}"#,
    ] {
        let old = serde_json::from_str::<crate::protocol::RpcRequest>(line)
            .map(drop)
            .map_err(|e| e.to_string());
        let new = serde_json::from_str::<Envelope>(line)
            .map(drop)
            .map_err(|e| {
                e.to_string()
                    .replace("struct Envelope", "struct RpcRequest")
            });
        assert_eq!(new, old, "{line}");
    }
}

#[test]
fn a_request_id_longer_than_the_limit_is_refused_before_any_work() {
    let monitor = Monitor::with(MAX_WORKER_LINE);
    let (mut conn, wire) = conn(&monitor);
    let id = "x".repeat(5000);
    send(
        &mut conn,
        &format!(r#"{{"id":"{id}","method":"session.schemas"}}"#),
    );
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_RPC_PARSE"),
        "{lines:?}"
    );
    assert!(lines[0].len() < 400, "{}", lines[0].len());
    conn.finish();
}
