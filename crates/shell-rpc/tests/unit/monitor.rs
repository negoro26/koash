use std::fs;
use std::fs::File;
use std::io::{BufRead, BufReader, Read, Write};
use std::os::fd::OwnedFd;
use std::sync::mpsc::{self, Receiver, Sender};
use std::time::{Duration, Instant};

use super::*;

impl Monitor {
    fn with(memory_mb: u64, line_cap: usize, cgroups: Option<Cgroups>) -> Self {
        Self::quick_to_close(Self::with_server(
            limits::Server::plain(memory_mb),
            line_cap,
            cgroups,
        ))
    }

    fn with_tombstone_cap(cap: usize) -> Self {
        Self::quick_to_close(Self::with_caps(
            limits::Server::plain(1024),
            MAX_CONTROL_REPLY,
            None,
            cap,
        ))
    }

    fn quick_to_close(self) -> Self {
        self.0.close_grace_ms.store(200, Ordering::Relaxed);
        self
    }
}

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
    exec_line_with(&id.to_string(), sid)
}

fn exec_line_with(id: &str, sid: &str) -> String {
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
    fake_with_control(monitor, sid, parent, None, false, channel)
}

fn mortal_worker(monitor: &Monitor, sid: &str, parent: Option<&str>) -> Fake {
    fake_with_control(monitor, sid, parent, None, true, drop)
}

fn fake_with_control(
    monitor: &Monitor,
    sid: &str,
    parent: Option<&str>,
    answer: Option<String>,
    mortal: bool,
    channel: impl Fn(UnixStream) + Send + Sync + 'static,
) -> Fake {
    let (worker, control) = monitor
        .worker(
            Role::Session(sid.to_string()),
            parent.map(str::to_string),
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let (watched, owner) = (Arc::clone(&worker), monitor.clone());
    let (seen, orders): (Sender<String>, Receiver<String>) = mpsc::channel();
    let channel = Arc::new(channel);
    thread::spawn(move || {
        let mut channels = Vec::new();
        loop {
            match link::receive(&control) {
                Ok(Some((Order::Channel, Some(fd)))) => {
                    let (channel, stream) = (Arc::clone(&channel), UnixStream::from(fd));
                    if mortal {
                        channels.extend(stream.try_clone());
                    }
                    thread::spawn(move || channel(stream));
                }
                Ok(Some((order, _))) => {
                    let _ = seen.send(format!("{order:?}"));
                    if let Some(answer) = &answer {
                        let _ = link::reply(&control, answer.as_bytes());
                    }
                }
                _ => {
                    let _ = seen.send("control closed".to_string());
                    if mortal {
                        for channel in &channels {
                            let _ = channel.shutdown(Shutdown::Both);
                        }
                        watched.exit.mark_dead();
                        owner.retire(&watched);
                        watched.exit.finish("exited with status 0".to_string());
                    }
                    return;
                }
            }
        }
    });
    assert!(monitor.settle(sid, Some(&worker)).is_ok());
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
fn a_reply_over_the_line_limit_ends_that_worker_and_answers_the_asker() {
    let monitor = Monitor::with(1024, 4096, None);
    let huge = format!("{}\n", "x".repeat(64 * 1024));
    let fake = fake_with_control(&monitor, "big", None, Some(huge), false, drop);
    let mut gate = gate_pair(&fake.worker);
    let error = fake.worker.ask(&Order::ConfineHelper, None).unwrap_err();
    assert_eq!(error.code, Code::SessionLost);
    assert!(error.message.contains("byte limit"), "{error:?}");
    assert_eq!(fake.orders.recv_timeout(PATIENCE).unwrap(), "ConfineHelper");
    assert_eq!(
        fake.orders.recv_timeout(PATIENCE).unwrap(),
        "control closed"
    );
    assert_eq!(kill_order(&mut gate), Some(supervisor::KILL));
}

#[test]
fn a_second_request_with_an_id_already_in_flight_is_refused_not_misread() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "slow", None, |stream| requests(stream, |_, _| {}));
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "slow"));
    send(&mut conn, &exec_line(1, "slow"));
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_RPC_PARAMS"),
        "{lines:?}"
    );
    assert!(lines[0].contains("already in flight"), "{lines:?}");
    send(&mut conn, &exec_line(2, "slow"));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(wire.lines().len(), 1);
}

#[test]
fn two_id_less_requests_in_flight_are_refused_alike() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "slow", None, |stream| requests(stream, |_, _| {}));
    let (mut conn, wire) = conn(&monitor);
    let line = r#"{"method":"exec","params":{"session_id":"slow","command":"true"}}"#;
    send(&mut conn, line);
    send(&mut conn, line);
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert!(
        lines[0].contains("id-less") && lines[0].contains("in flight"),
        "{lines:?}"
    );
}

#[test]
fn a_fork_of_a_session_whose_worker_is_gone_is_answered_and_nothing_is_started() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let fake = fake_worker(&monitor, "gone", None, drop);
    fake.worker.dismiss();
    fake.worker.exit.mark_dead();
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(4, "gone"));
    let lines = wire.until("an answer", |l| !l.is_empty());
    assert_eq!(id_of(&lines[0]), 4, "{lines:?}");
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    conn.finish();
}

#[test]
fn a_fork_of_a_session_that_does_not_exist_is_not_found() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(4, "nowhere"));
    let lines = wire.until("an answer", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_NOT_FOUND"),
        "{lines:?}"
    );
}

#[test]
fn the_workers_private_fork_method_is_not_a_client_method() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (mut conn, wire) = conn(&monitor);
    send(
        &mut conn,
        r#"{"id":3,"method":"worker.fork","params":{"session_id":"s","isolated":false,"token":"copy-1"}}"#,
    );
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_RPC_METHOD"),
        "{lines:?}"
    );
    assert_eq!(id_of(&lines[0]), 3);
}

#[test]
fn a_session_id_over_the_limit_is_refused_before_any_lookup() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (mut conn, wire) = conn(&monitor);
    let sid = "s".repeat(300);
    send(&mut conn, &exec_line(1, &sid));
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_RPC_PARAMS"),
        "{lines:?}"
    );
    assert!(lines[0].len() < 300, "{}", lines[0].len());
}

#[test]
fn a_line_the_monitor_answers_waits_for_a_long_relayed_line_instead_of_cutting_into_it() {
    let monitor = Monitor::with(1024, 4096, None);
    let body = "a".repeat(200 * 1024);
    let sent = body.clone();
    fake_worker(&monitor, "slowline", None, move |stream| {
        let sent = sent.clone();
        requests(stream, move |id, out| {
            let line = format!(r#"{{"event":"stream_chunk","id":{id},"stdout":"{sent}"}}"#);
            let (first, rest) = line.split_at(100 * 1024);
            out.write_all(first.as_bytes()).unwrap();
            thread::sleep(Duration::from_millis(300));
            writeln!(out, "{rest}").unwrap();
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "slowline"));
    thread::sleep(Duration::from_millis(100));
    send(&mut conn, r#"{"id":2,"method":"no.such.method"}"#);
    let lines = wire.until("every line", |l| l.len() == 3);
    let parsed: Vec<Value> = lines
        .iter()
        .map(|l| serde_json::from_str(l).unwrap_or_else(|e| panic!("torn line: {e}")))
        .collect();
    assert_eq!(parsed[0]["stdout"].as_str().map(str::len), Some(body.len()));
    assert!(parsed[1..].iter().any(|l| l["event"] == "completed"));
    assert!(
        parsed[1..]
            .iter()
            .any(|l| l["error"]["code"] == "E_RPC_METHOD")
    );
    conn.finish();
}

#[test]
fn a_worker_that_dies_mid_line_leaves_the_loss_notice_on_a_line_of_its_own() {
    let monitor = Monitor::with(1024, 4096, None);
    fake_worker(&monitor, "dies", None, |stream| {
        requests(stream, |id, out| {
            let head = format!(
                r#"{{"event":"stream_chunk","id":{id},"stdout":"{}"#,
                "a".repeat(100 * 1024)
            );
            out.write_all(head.as_bytes()).unwrap();
            out.shutdown(Shutdown::Both).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(9, "dies"));
    let lines = wire.until("the loss", |l| l.len() == 2);
    assert!(lines[0].ends_with("aaaa"), "{:.50}", lines[0]);
    assert_eq!(id_of(&lines[1]), 9);
    assert_eq!(
        code_of(&lines[1]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    conn.finish();
}

#[test]
fn a_link_whose_worker_dropped_it_leaves_the_connections_table() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "flaky", None, drop);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "flaky"));
    wire.until("the loss", |l| l.len() == 1);
    let end = Instant::now() + PATIENCE;
    while !conn.sessions.is_empty() {
        conn.flush_links();
        assert!(Instant::now() < end, "the dead link is still held");
        thread::sleep(Duration::from_millis(5));
    }
}

#[test]
fn a_long_stream_chunk_passes_through_whole_whatever_the_line_limit() {
    let monitor = Monitor::with(1024, 4096, None);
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
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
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
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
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
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("late".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("late").unwrap().0);
    worker.exit.mark_dead();
    assert!(monitor.settle("late", Some(&worker)).is_err());
    assert!(monitor.lookup("late").is_none());
    assert!(monitor.claim("late").unwrap().0);
}

#[test]
fn retiring_a_worker_that_does_not_hold_the_entry_orphans_nobody() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let parent = fake_worker(&monitor, "p", None, drop);
    let child = fake_worker(&monitor, "c", Some("p"), drop);
    let (stranger, _control) = monitor
        .worker(
            Role::Session("p".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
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

fn close_line(id: u64, sid: &str) -> String {
    format!(r#"{{"id":{id},"method":"session.close","params":{{"session_id":"{sid}"}}}}"#)
}

fn closed_ids(line: &str) -> Vec<String> {
    let mut ids: Vec<String> = serde_json::from_value(
        serde_json::from_str::<Value>(line).unwrap()["result"]["closed"].clone(),
    )
    .unwrap();
    ids.sort();
    ids
}

#[test]
fn closing_a_session_ends_its_worker_and_forgets_its_id() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let fake = mortal_worker(&monitor, "gone", None);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &close_line(1, "gone"));
    let lines = wire.until("an answer", |l| !l.is_empty());
    assert_eq!(id_of(&lines[0]), 1);
    assert_eq!(closed_ids(&lines[0]), ["gone"], "{lines:?}");
    assert_eq!(
        fake.orders.recv_timeout(PATIENCE).unwrap(),
        "control closed"
    );
    assert!(fake.worker.exit.gone());
    assert!(monitor.lookup("gone").is_none());
    for line in [
        exec_line(2, "gone"),
        fork_line(3, "gone"),
        close_line(4, "gone"),
    ] {
        send(&mut conn, &line);
    }
    let lines = wire.until("three refusals", |l| l.len() == 4);
    for line in &lines[1..] {
        assert_eq!(
            code_of(line).as_deref(),
            Some("E_SESSION_NOT_FOUND"),
            "{lines:?}"
        );
    }
    conn.finish();
}

#[test]
fn closing_a_session_that_does_not_exist_is_not_found() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &close_line(7, "nowhere"));
    send(
        &mut conn,
        r#"{"id":8,"method":"session.close","params":{}}"#,
    );
    let lines = wire.until("two answers", |l| l.len() == 2);
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_NOT_FOUND"),
        "{lines:?}"
    );
    assert_eq!(
        code_of(&lines[1]).as_deref(),
        Some("E_RPC_PARAMS"),
        "{lines:?}"
    );
}

#[test]
fn closing_a_parent_ends_its_isolated_descendants_and_spares_plain_forks() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let parent = mortal_worker(&monitor, "p", None);
    let isolated = mortal_worker(&monitor, "i", Some("p"));
    let grandchild = mortal_worker(&monitor, "g", Some("i"));
    let plain = mortal_worker(&monitor, "f", None);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &close_line(1, "p"));
    let lines = wire.until("an answer", |l| !l.is_empty());
    assert_eq!(closed_ids(&lines[0]), ["g", "i", "p"], "{lines:?}");
    for fake in [&parent, &isolated, &grandchild] {
        assert!(fake.worker.exit.gone());
    }
    assert!(!plain.worker.exit.gone());
    assert!(monitor.lookup("f").is_some());
    for gone in ["p", "i", "g"] {
        assert!(monitor.lookup(gone).is_none(), "{gone}");
    }
    conn.finish();
}

#[test]
fn a_request_in_flight_when_its_session_is_closed_is_answered_as_lost() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (seen, arrived) = mpsc::channel();
    let seen = Mutex::new(seen);
    let fake = fake_with_control(&monitor, "busy", None, None, true, move |stream| {
        let seen = lock(&seen).clone();
        requests(stream, move |id, _| {
            let _ = seen.send(id);
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "busy"));
    assert_eq!(arrived.recv_timeout(PATIENCE).unwrap(), 1);
    assert!(wire.lines().is_empty(), "{:?}", wire.lines());
    send(&mut conn, &close_line(2, "busy"));
    let lines = wire.until("both answers", |l| l.len() == 2);
    let exec = lines.iter().find(|l| id_of(l) == 1).unwrap();
    assert_eq!(
        code_of(exec).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    let close = lines.iter().find(|l| id_of(l) == 2).unwrap();
    assert_eq!(closed_ids(close), ["busy"], "{lines:?}");
    assert!(fake.worker.exit.gone());
    conn.finish();
}

#[test]
fn closing_a_session_whose_worker_misses_the_grace_says_it_is_still_running() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let stuck = fake_worker(&monitor, "stuck", None, drop);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &close_line(1, "stuck"));
    let lines = wire.until("an answer", |l| !l.is_empty());
    let reply: Value = serde_json::from_str(&lines[0]).unwrap();
    assert_eq!(
        reply["result"]["closed"],
        serde_json::json!(["stuck"]),
        "{reply}"
    );
    assert_eq!(
        reply["result"]["still_running"],
        serde_json::json!(["stuck"]),
        "{reply}"
    );
    assert!(!stuck.worker.exit.gone());
    conn.finish();
}

#[test]
fn closing_a_session_whose_parent_chain_loops_still_returns() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let old = mortal_worker(&monitor, "b", None);
    mortal_worker(&monitor, "a", Some("b"));
    monitor.retire(&old.worker);
    mortal_worker(&monitor, "b", Some("a"));
    let (done, finished) = mpsc::channel();
    let closing = monitor.clone();
    thread::spawn(move || {
        let worker = closing.lookup("a").unwrap();
        let released = closing.release(&worker).map(|workers| workers.len());
        let _ = done.send(released);
    });
    let released = finished
        .recv_timeout(Duration::from_secs(1))
        .expect("release never returned");
    assert_eq!(released, Some(2));
}

#[test]
fn a_fork_is_not_registered_once_its_isolated_parent_is_gone() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (child, _control) = monitor
        .worker(
            Role::Session("c".to_string()),
            Some("p".to_string()),
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("c").unwrap().0);
    assert!(monitor.settle("c", Some(&child)).is_err());
    assert!(monitor.lookup("c").is_none());
    let _parent = mortal_worker(&monitor, "p", None);
    let (child, _control) = monitor
        .worker(
            Role::Session("c".to_string()),
            Some("p".to_string()),
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("c").unwrap().0);
    assert!(monitor.settle("c", Some(&child)).is_ok());
    assert!(monitor.lookup("c").is_some());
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
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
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

#[test]
fn a_complete_line_reaches_the_client_even_while_the_next_one_is_half_written() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "half", None, |stream| {
        requests(stream, |id, out| {
            let whole = format!(r#"{{"event":"completed","id":{id},"exit_code":0}}"#);
            write!(out, "{whole}\n{{\"event\":\"strea").unwrap();
            thread::sleep(Duration::from_millis(900));
            writeln!(out, r#"m_chunk"}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "half"));
    thread::sleep(Duration::from_millis(300));
    let lines = wire.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert!(lines[0].contains(r#""event":"completed""#), "{lines:?}");
    conn.finish();
}

#[test]
fn a_fork_ticket_is_taken_per_outstanding_copy_and_given_back() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let fake = fake_worker(&monitor, "p", None, drop);
    let held: Vec<_> = (0..MAX_OUTSTANDING)
        .map(|_| fake.worker.admit_fork().unwrap())
        .collect();
    assert!(fake.worker.admit_fork().is_none());
    drop(held);
    assert!(fake.worker.admit_fork().is_some());
}

#[test]
fn a_fork_over_the_outstanding_limit_is_refused_as_busy_before_anything_starts() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let fake = fake_worker(&monitor, "busy", None, drop);
    fake.worker.forks.store(MAX_OUTSTANDING, Ordering::SeqCst);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(2, "busy"));
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_BUSY"),
        "{lines:?}"
    );
    assert_eq!(id_of(&lines[0]), 2);
}

#[test]
fn a_copy_that_is_not_acknowledged_is_revoked_by_whoever_resolves_its_slot() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let fake = fake_worker(&monitor, "p", None, drop);
    let capture = |worker: &Arc<Worker>| {
        let (sender, _receiver) = mpsc::channel();
        Capture {
            sender,
            revoke: Some((Arc::clone(worker), "t".to_string())),
            _ticket: None,
        }
    };
    capture(&fake.worker).finish(Ok(br#"{"id":"t","result":{}}"#.to_vec()));
    assert!(
        fake.orders
            .recv_timeout(Duration::from_millis(200))
            .is_err()
    );
    capture(&fake.worker).finish(Ok(br#"{"id":"t","error":{"code":"E_SNAPSHOT"}}"#.to_vec()));
    assert!(
        fake.orders
            .recv_timeout(PATIENCE)
            .unwrap()
            .contains("Revoke")
    );
    capture(&fake.worker).finish(Err(lost(&Role::Session("p".to_string()), None)));
    assert!(
        fake.orders
            .recv_timeout(PATIENCE)
            .unwrap()
            .contains("Revoke")
    );
}

#[test]
fn a_failed_fork_frees_the_clients_id_while_the_parent_has_not_answered() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (seen, requests_seen) = mpsc::channel::<String>();
    let seen = Mutex::new(seen);
    fake_worker(&monitor, "parent", None, move |stream| {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let _ = lock(&seen).send(line);
        }
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &fork_line(7, "parent"));
    let lines = wire.until("the failed fork's answer", |l| !l.is_empty());
    assert_eq!(id_of(&lines[0]), 7, "{lines:?}");
    let sent: Value = serde_json::from_str(&requests_seen.recv_timeout(PATIENCE).unwrap()).unwrap();
    assert_eq!(sent["method"], "worker.fork");
    assert!(
        sent["id"]
            .as_str()
            .is_some_and(|id| id.starts_with("copy-")),
        "{sent}"
    );
    send(&mut conn, &exec_line(7, "parent"));
    thread::sleep(Duration::from_millis(150));
    assert_eq!(wire.lines().len(), 1, "{:?}", wire.lines());
}

#[test]
fn a_relayed_line_is_not_held_back_by_a_captured_ack_that_follows_it() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "batch", None, |stream| {
        let mut reply = stream.try_clone().unwrap();
        let mut asked = Vec::new();
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            asked.push(serde_json::from_str::<Value>(&line).unwrap()["id"].clone());
            if asked.len() == 2 {
                let done = format!(r#"{{"event":"completed","id":{},"exit_code":0}}"#, asked[0]);
                let ack = format!(r#"{{"id":{},"result":{{}}}}"#, asked[1]);
                reply
                    .write_all(format!("{done}\n{ack}\n").as_bytes())
                    .unwrap();
            }
        }
    });
    let (mut conn, wire) = conn(&monitor);
    let (sender, _receiver) = mpsc::channel();
    let capture = Slot {
        id: Some(Value::String("copy-9".into())),
        capture: Some(Capture {
            sender,
            revoke: None,
            _ticket: None,
        }),
    };
    send(&mut conn, &exec_line(1, "batch"));
    conn.deliver(
        "batch",
        capture,
        br#"{"id":"copy-9","method":"worker.fork"}"#,
    )
    .ok()
    .unwrap();
    conn.flush_links();
    thread::sleep(Duration::from_millis(400));
    let lines = wire.lines();
    assert_eq!(
        lines.len(),
        1,
        "the completed line is still in the buffer: {lines:?}"
    );
    conn.finish();
}

#[test]
fn a_fork_whose_token_equals_a_clients_request_id_takes_the_next_token() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (seen, requests_seen) = mpsc::channel::<String>();
    let seen = Mutex::new(seen);
    fake_worker(&monitor, "parent", None, move |stream| {
        for line in BufReader::new(stream).lines().map_while(Result::ok) {
            let _ = lock(&seen).send(line);
        }
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line_with(r#""copy-1""#, "parent"));
    let first: Value =
        serde_json::from_str(&requests_seen.recv_timeout(PATIENCE).unwrap()).unwrap();
    assert_eq!(first["id"], "copy-1");
    send(&mut conn, &fork_line(50, "parent"));
    let lines = wire.until("the fork's answer", |l| !l.is_empty());
    assert!(!lines[0].contains("already in flight"), "{lines:?}");
    assert_eq!(id_of(&lines[0]), 50, "{lines:?}");
    let sent: Value = serde_json::from_str(&requests_seen.recv_timeout(PATIENCE).unwrap()).unwrap();
    assert_eq!(sent["id"], "copy-2");
}

#[test]
fn the_workers_token_table_holds_twice_what_the_monitor_admits() {
    let handoffs = crate::handoff::Handoffs::default();
    for n in 0..MAX_OUTSTANDING * 2 {
        handoffs.put(format!("t{n}"), UnixStream::pair().unwrap().0);
    }
    for n in 0..MAX_OUTSTANDING * 2 {
        assert!(handoffs.take(&format!("t{n}")).is_ok(), "t{n} was dropped");
    }
}

fn create_line(id: u64) -> String {
    format!(r#"{{"id":{id},"method":"session.create","params":{{}}}}"#)
}

#[test]
fn a_worker_that_stops_in_the_middle_of_a_line_is_ended_and_the_client_told() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    monitor.0.mid_line_ms.store(200, Ordering::Relaxed);
    let fake = fake_worker(&monitor, "stuck", None, |stream| {
        requests(stream, |id, out| {
            let head = format!(
                r#"{{"event":"stream_chunk","id":{id},"stdout":"{}"#,
                "a".repeat(100 * 1024)
            );
            out.write_all(head.as_bytes()).unwrap();
            thread::sleep(Duration::from_secs(30));
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(4, "stuck"));
    let lines = wire.until("the loss", |l| l.len() == 2);
    assert_eq!(id_of(&lines[1]), 4, "{lines:?}");
    assert_eq!(
        code_of(&lines[1]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    assert!(lines[1].contains("middle of a line"), "{lines:?}");
    assert_eq!(
        fake.orders.recv_timeout(PATIENCE).unwrap(),
        "control closed"
    );
}

fn gate_pair(worker: &Worker) -> File {
    let (read, write) = std::io::pipe().unwrap();
    *lock(&worker.gate) = Some(File::from(OwnedFd::from(write)));
    File::from(OwnedFd::from(read))
}

fn kill_order(gate: &mut File) -> Option<u8> {
    let mut byte = [0u8; 1];
    (gate.read(&mut byte).unwrap_or(0) == 1).then_some(byte[0])
}

#[test]
fn a_worker_ended_for_stalling_is_told_to_die_not_only_disconnected() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    monitor.0.mid_line_ms.store(200, Ordering::Relaxed);
    let fake = fake_worker(&monitor, "frozen", None, |stream| {
        requests(stream, |id, out| {
            let head = format!(
                r#"{{"event":"stream_chunk","id":{id},"stdout":"{}"#,
                "a".repeat(100 * 1024)
            );
            out.write_all(head.as_bytes()).unwrap();
            thread::sleep(Duration::from_secs(30));
        });
    });
    let mut gate = gate_pair(&fake.worker);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(4, "frozen"));
    wire.until("the loss", |l| l.len() == 2);
    assert_eq!(kill_order(&mut gate), Some(supervisor::KILL));
}

#[test]
fn a_quiet_worker_between_lines_is_left_alone() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    monitor.0.mid_line_ms.store(100, Ordering::Relaxed);
    fake_worker(&monitor, "calm", None, |stream| {
        requests(stream, |id, out| {
            thread::sleep(Duration::from_millis(400));
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "calm"));
    let lines = wire.until("the answer", |l| !l.is_empty());
    assert!(lines[0].contains("completed"), "{lines:?}");
    conn.finish();
}

#[test]
fn the_session_limit_refuses_create_auto_create_and_fork_by_name() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    monitor.0.max_sessions.store(2, Ordering::Relaxed);
    fake_worker(&monitor, "one", None, drop);
    fake_worker(&monitor, "two", None, drop);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &create_line(1));
    send(
        &mut conn,
        r#"{"id":2,"method":"exec","params":{"session_id":"new","command":"true","auto_create":true}}"#,
    );
    send(&mut conn, &fork_line(3, "one"));
    let lines = wire.until("three refusals", |l| l.len() == 3);
    for (line, id) in lines.iter().zip([1, 2, 3]) {
        assert_eq!(id_of(line), id, "{lines:?}");
        assert_eq!(
            code_of(line).as_deref(),
            Some("E_SESSION_LIMIT"),
            "{lines:?}"
        );
        assert!(line.contains("KOA_MAX_SESSIONS"), "{line}");
    }
    send(&mut conn, &exec_line(4, "one"));
    thread::sleep(Duration::from_millis(100));
    assert_eq!(
        wire.lines().len(),
        3,
        "an existing session must still be served"
    );
}

#[test]
fn a_birth_result_carries_the_limits_the_session_got() {
    let monitor = Monitor::with(2048, MAX_CONTROL_REPLY, None);
    let granted = monitor.0.limits.defaults();
    let (line, ceiling) = monitor.take_ceiling_and_with_limits(
        r#"{"id":1,"result":{"session_id":"sess-1","ceiling":"opaque-token"}}"#.to_string() + "\n",
        granted,
    );
    assert_eq!(ceiling, Some(CeilingText("opaque-token".to_string())));
    let reply: Value = serde_json::from_str(&line).unwrap();
    assert_eq!(
        reply["result"]["limits"],
        serde_json::json!({"memory_mb": 2048, "idle_secs": 900, "cgroup": false})
    );
    assert_eq!(reply["result"]["session_id"], "sess-1");
    assert!(reply["result"].get("ceiling").is_none(), "{reply}");
    assert_eq!(
        monitor.take_ceiling_and_with_limits("not json\n".to_string(), granted),
        ("not json\n".to_string(), None)
    );
}

#[test]
fn a_session_whose_cgroup_cannot_be_made_does_not_start_unbounded() {
    let base = std::env::temp_dir().join(format!("koa-no-such-base-{}", std::process::id()));
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, Some(Cgroups::at(base)));
    let error = monitor
        .spawn(
            Role::Session("s".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .err()
        .expect("the worker started without its group");
    assert!(error.to_string().contains("cgroup"), "{error}");
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &create_line(5));
    let lines = wire.until("a refusal", |l| !l.is_empty());
    assert_eq!(id_of(&lines[0]), 5);
    assert_eq!(code_of(&lines[0]).as_deref(), Some("E_SPAWN"), "{lines:?}");
    assert!(lines[0].contains("cgroup"), "{lines:?}");
}

#[test]
fn an_abort_is_reported_as_a_memory_limit_only_where_the_rlimit_is_the_limit() {
    use std::os::unix::process::ExitStatusExt;
    let aborted = || Ok(ExitStatus::from_raw(6));
    assert!(describe(aborted(), 1024, false, true).contains("rlimit"));
    let plain = describe(aborted(), 1024, false, false);
    assert!(!plain.contains("limit"), "{plain}");
    let at_limit = describe(Ok(ExitStatus::from_raw(9)), 1024, true, false);
    assert!(at_limit.contains("1024 MiB memory limit"), "{at_limit}");
}

#[test]
fn client_session_ids_never_name_the_servers_own_groups() {
    let named = |sid: &str| group_name(&Role::Session(sid.to_string()), 7);
    assert_eq!(group_name(&Role::Helper, 7), "_helper-7");
    assert_eq!(named("sess-3"), "s-sess-3-7");
    for reserved in ["helper", "_helper-7", "_monitor", "koash-1-2", "x-7"] {
        let name = named(reserved);
        assert!(!name.starts_with('_'), "{name}");
        assert_ne!(name, reserved);
    }
    assert_eq!(named("../up"), "x-7");
    assert_eq!(named("a/b"), "x-7");
}

#[test]
fn a_reborn_session_never_shares_the_group_its_dead_worker_is_still_leaving() {
    let role = Role::Session("job-1".to_string());
    assert_ne!(group_name(&role, 1), group_name(&role, 2));
}

#[test]
fn group_names_follow_session_ids_when_they_are_safe_paths() {
    for ok in ["sess-12", "a.b_c-d", "x"] {
        assert!(group_name_is_safe(ok), "{ok}");
    }
    for bad in ["", "../up", "a/b", ".hidden", "-lead", &"x".repeat(65)] {
        assert!(!group_name_is_safe(bad), "{bad}");
    }
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test owns its scratch directories under the temp dir; no agent names them"
)]
fn a_clean_exit_reaps_the_helper_group_before_leaving() {
    let own = std::env::temp_dir().join(format!("koa-leave-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&own);
    fs::create_dir_all(&own).unwrap();
    fs::create_dir(own.join("helper")).unwrap();
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, Some(Cgroups::at(own.clone())));
    let (helper, control) = monitor
        .worker(Role::Helper, None, monitor.0.limits.defaults())
        .unwrap();
    let watched = Arc::clone(&helper);
    let owner = monitor.clone();
    let helper_dir = own.join("helper");
    thread::spawn(move || {
        while matches!(link::receive(&control), Ok(Some(_))) {}
        thread::sleep(Duration::from_millis(300));
        let _ = fs::remove_dir(helper_dir);
        watched.exit.mark_dead();
        owner.retire(&watched);
        watched.exit.finish("exited with status 0".to_string());
    });
    *lock(&monitor.0.helper) = Some(Arc::clone(&helper));
    let started = Instant::now();
    monitor.leave();
    let elapsed = started.elapsed();
    assert!(
        elapsed >= Duration::from_millis(300),
        "the exit path returned after {elapsed:?}, before the helper was reaped"
    );
    assert!(helper.exit.gone());
    assert!(
        !own.join("helper").exists(),
        "the helper group outlived the helper"
    );
    fs::remove_dir_all(&own).unwrap();
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test spawns a scratch sleep child to verify Worker::terminate kills a real process"
)]
fn a_stalled_worker_process_is_killed_not_only_dismissed() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("stalled-proc".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let mut child = Command::new("sleep").arg("100").spawn().unwrap();
    *lock(&worker.pid) = Some(Pid::from_raw(child.id() as i32));
    worker.stall();
    let deadline = Instant::now() + Duration::from_secs(2);
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break status;
        }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            panic!("stalled worker process is still alive");
        }
        thread::sleep(Duration::from_millis(10));
    };
    assert_eq!(status.signal(), Some(Signal::SIGKILL as i32));
}

#[test]
#[expect(
    clippy::disallowed_methods,
    reason = "the test creates a scratch cgroup.kill file under the temp dir; no agent names it"
)]
fn terminating_a_worker_writes_cgroup_kill() {
    let dir = std::env::temp_dir().join(format!("koa-terminate-test-{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).unwrap();
    let kill_file = dir.join("cgroup.kill");
    fs::write(&kill_file, "0").unwrap();
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (worker, _control) = monitor
        .worker(
            Role::Session("grp-term".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    *lock(&worker.group) = Some(dir.clone());
    worker.terminate();
    assert_eq!(fs::read_to_string(&kill_file).unwrap(), "1");
    fs::remove_dir_all(&dir).unwrap();
}

#[test]
fn a_worker_line_answering_another_links_request_is_dropped() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    fake_worker(&monitor, "spoof", None, |stream| {
        requests(stream, |id, out| {
            writeln!(out, r#"{{"id":"B","result":{{"spoofed":true}}}}"#).unwrap();
            writeln!(
                out,
                r#"{{"event":"stream_chunk","id":"unknown","stdout":"bad"}}"#
            )
            .unwrap();
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "spoof"));
    wire.until("the real answer", |l| !l.is_empty());
    thread::sleep(Duration::from_millis(100));
    let lines = wire.lines();
    assert_eq!(lines.len(), 1, "{lines:?}");
    assert_eq!(lines[0], r#"{"event":"completed","id":1,"exit_code":0}"#);
    conn.finish();
}

#[test]
fn a_worker_sending_too_many_rogue_lines_is_dismissed_and_killed() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let long = "x".repeat(100 * 1024);
    let fake = fake_worker(&monitor, "flood", None, move |stream| {
        let long = long.clone();
        requests(stream, move |id, out| {
            writeln!(
                out,
                r#"{{"event":"stream_chunk","id":"other","stdout":"{long}"}}"#
            )
            .unwrap();
            for n in 1..MAX_ROGUE_LINES {
                writeln!(out, r#"{{"id":"other-{n}","result":{{}}}}"#).unwrap();
            }
            writeln!(out, r#"{{"event":"completed","id":{id},"exit_code":0}}"#).unwrap();
        });
    });
    let mut gate = gate_pair(&fake.worker);
    let (mut conn, wire) = conn(&monitor);
    send(&mut conn, &exec_line(1, "flood"));
    let lines = wire.until("the loss", |l| !l.is_empty());
    assert_eq!(id_of(&lines[0]), 1, "{lines:?}");
    assert_eq!(
        code_of(&lines[0]).as_deref(),
        Some("E_SESSION_LOST"),
        "{lines:?}"
    );
    assert_eq!(kill_order(&mut gate), Some(supervisor::KILL));
    assert_eq!(fake.worker.rogue.load(Ordering::Relaxed), MAX_ROGUE_LINES);
    conn.finish();
}

#[test]
fn a_new_create_never_receives_a_dead_clients_id_or_its_floor() {
    let monitor = Monitor::with(1024, MAX_CONTROL_REPLY, None);
    let (first, _control) = monitor
        .worker(
            Role::Session("sess-1".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let token = CeilingText(r#"{"allow_network":false,"writable_paths":[],"dry_run":true}"#.into());
    let _ = first.ceiling.set(token.clone());
    assert!(monitor.claim("sess-1").unwrap().0);
    assert!(monitor.settle("sess-1", Some(&first)).is_ok());
    monitor.retire(&first);
    let (claimed, floor) = monitor.claim("sess-1").unwrap();
    assert!(claimed);
    assert_eq!(floor, Some(token));
    assert!(monitor.settle("sess-1", None).is_ok());
    let allocated = monitor.allocate().unwrap();
    assert_ne!(allocated, "sess-1");
}

#[test]
fn a_full_tombstone_table_refuses_a_new_restricted_session() {
    let monitor = Monitor::with_tombstone_cap(1);
    let token = CeilingText(r#"{"allow_network":false,"writable_paths":[],"dry_run":true}"#.into());
    let (one, _control) = monitor
        .worker(
            Role::Session("one".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = one.ceiling.set(token.clone());
    assert!(monitor.claim("one").unwrap().0);
    assert!(monitor.settle("one", Some(&one)).is_ok());
    monitor.retire(&one);

    let (two, _control) = monitor
        .worker(
            Role::Session("two".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = two.ceiling.set(token.clone());
    assert!(monitor.claim("two").unwrap().0);
    let refused = monitor.settle("two", Some(&two)).unwrap_err();
    assert_eq!(refused.code, Code::SessionLimit);
    assert!(
        refused.message.contains("tombstone") && refused.message.contains("ceiling"),
        "{refused:?}"
    );
    assert!(monitor.lookup("two").is_none());

    let (free, _control) = monitor
        .worker(
            Role::Session("free".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    assert!(monitor.claim("free").unwrap().0);
    assert!(monitor.settle("free", Some(&free)).is_ok());

    let (claimed, floor) = monitor.claim("one").unwrap();
    assert!(claimed);
    assert_eq!(floor, Some(token.clone()));
    let (reborn, _control) = monitor
        .worker(
            Role::Session("one".to_string()),
            None,
            monitor.0.limits.defaults(),
        )
        .unwrap();
    let _ = reborn.ceiling.set(token.clone());
    assert!(monitor.settle("one", Some(&reborn)).is_ok());
    monitor.retire(&reborn);
    assert_eq!(lock(&monitor.0.table).ended.get("one"), Some(&token));
    assert_eq!(lock(&monitor.0.table).ended.len(), 1);
}
