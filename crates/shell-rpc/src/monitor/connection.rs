use std::collections::HashMap;
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::Shutdown;
use std::ops::ControlFlow;
use std::os::fd::AsFd;
use std::os::unix::net::UnixStream;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use serde_json::Value;
use shell_core::value::{Code, StructuredDiagnostic};

use super::{
    CHANNEL_BUFFER, ForkTicket, LINE_START, MAX_TOKEN_SKIPS, Monitor, Role, Verdict, Worker, lock,
    lost, verdict,
};
use crate::frame::{self, Arrival};
use crate::handoff::MAX_OUTSTANDING;
use crate::link::Order;
use crate::protocol::{
    Envelope, ExecParams, ForkOrder, ForkParams, LimitRequest, SessionIdParams, answer_id,
    answer_line, diag, io_err, line_id, not_found,
};

impl Monitor {
    pub(super) fn serve<R: Read, W: Write + Send + 'static>(
        &self,
        reader: R,
        writer: W,
        at_end: impl FnOnce(),
    ) -> Result<(), StructuredDiagnostic> {
        let client = Arc::new(Client {
            out: Mutex::new(BufWriter::with_capacity(CHANNEL_BUFFER, Box::new(writer))),
            broken: AtomicBool::new(false),
        });
        let mut conn = Conn {
            monitor: self.clone(),
            client,
            sessions: HashMap::new(),
            helper: None,
        };
        let read = frame::requests(reader, |arrival| conn.handle(arrival));
        at_end();
        conn.finish();
        read
    }
}

struct Client {
    out: Mutex<BufWriter<Box<dyn Write + Send>>>,
    broken: AtomicBool,
}

impl Client {
    fn put(&self, out: &mut BufWriter<Box<dyn Write + Send>>, bytes: &[u8], flush: bool) -> bool {
        if self.broken.load(Ordering::Relaxed) {
            return false;
        }
        let written = out
            .write_all(bytes)
            .and_then(|()| if flush { out.flush() } else { Ok(()) });
        if written.is_err() {
            self.broken.store(true, Ordering::Relaxed);
        }
        written.is_ok()
    }

    fn line(&self, bytes: &[u8], flush: bool) -> bool {
        self.put(&mut lock(&self.out), bytes, flush)
    }

    fn respond(&self, id: Option<&Value>, result: Result<Value, StructuredDiagnostic>) {
        self.line(&answer_line(id, result), true);
    }

    fn flush(&self) {
        let _ = lock(&self.out).flush();
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

type Answer = Result<Vec<u8>, StructuredDiagnostic>;

struct Capture {
    sender: mpsc::Sender<Answer>,
    revoke: Option<(Arc<Worker>, String)>,
    _ticket: Option<ForkTicket>,
}

impl Capture {
    fn finish(self, answer: Answer) {
        let acked = matches!(&answer, Ok(line) if matches!(verdict(line), Verdict::Succeeded));
        if let (false, Some((worker, token))) = (acked, &self.revoke) {
            let revoke = Order::Revoke {
                token: token.clone(),
            };
            let _ = worker.tell(&revoke, None);
        }
        let _ = self.sender.send(answer);
    }
}

struct Slot {
    id: Option<Value>,
    capture: Option<Capture>,
    has_policy: bool,
}

impl Slot {
    fn relay(id: Option<Value>, has_policy: bool) -> Self {
        Self {
            id,
            capture: None,
            has_policy,
        }
    }
}

type IdKey = Option<String>;

#[derive(Default)]
struct Queue {
    slots: HashMap<IdKey, (u64, Slot)>,
    next: u64,
    closed: bool,
}

#[derive(Default)]
struct Pending(Mutex<Queue>);

enum Refused {
    Closed(Slot),
    Duplicate(Slot),
}

fn key(id: &Option<Value>) -> IdKey {
    id.as_ref().map(Value::to_string)
}

impl Pending {
    fn push(&self, slot: Slot) -> Result<(), Refused> {
        let mut queue = lock(&self.0);
        if queue.closed {
            return Err(Refused::Closed(slot));
        }
        let key = key(&slot.id);
        if queue.slots.contains_key(&key) {
            return Err(Refused::Duplicate(slot));
        }
        let order = queue.next;
        queue.next += 1;
        queue.slots.insert(key, (order, slot));
        Ok(())
    }

    fn holds(&self, key: &IdKey) -> bool {
        lock(&self.0).slots.contains_key(key)
    }

    fn answered(&self, id: &Option<Value>) -> Option<Slot> {
        lock(&self.0).slots.remove(&key(id)).map(|(_, slot)| slot)
    }

    fn close(&self) -> Vec<Slot> {
        let mut queue = lock(&self.0);
        queue.closed = true;
        let mut held: Vec<(u64, Slot)> = queue.slots.drain().map(|(_, held)| held).collect();
        held.sort_by_key(|(order, _)| *order);
        held.into_iter().map(|(_, slot)| slot).collect()
    }

    fn is_closed(&self) -> bool {
        lock(&self.0).closed
    }
}

enum Window {
    Read,
    Ended,
    Stalled,
}

fn read_window(
    reader: &mut BufReader<UnixStream>,
    chunk: &mut Vec<u8>,
    patience: Option<Duration>,
) -> Window {
    let _ = reader.get_ref().set_read_timeout(patience);
    match reader.by_ref().take(LINE_START).read_until(b'\n', chunk) {
        Ok(1..) => Window::Read,
        Err(e)
            if matches!(
                e.kind(),
                std::io::ErrorKind::WouldBlock | std::io::ErrorKind::TimedOut
            ) =>
        {
            Window::Stalled
        }
        _ => Window::Ended,
    }
}

fn forward(stream: UnixStream, client: &Client, worker: &Worker, pending: &Pending) {
    let mut reader = BufReader::with_capacity(CHANNEL_BUFFER, stream);
    let mut chunk = Vec::new();
    let patience = Some(worker.mid_line);
    'lines: loop {
        chunk.clear();
        if !matches!(read_window(&mut reader, &mut chunk, None), Window::Read) {
            break;
        }
        let mut complete = chunk.last() == Some(&b'\n');
        let Some(id) = line_id(&chunk).filter(|id| pending.holds(&key(id))) else {
            let kill = worker.rogue_line();
            while !complete {
                chunk.clear();
                match read_window(&mut reader, &mut chunk, patience) {
                    Window::Read => complete = chunk.last() == Some(&b'\n'),
                    other => {
                        if matches!(other, Window::Stalled) {
                            worker.stall();
                        }
                        break 'lines;
                    }
                }
            }
            if kill {
                break 'lines;
            }
            continue;
        };
        let slot = answer_id(&chunk).and_then(|_| pending.answered(&id));
        if let Some(Slot {
            capture: Some(capture),
            ..
        }) = slot
        {
            let head = std::mem::take(&mut chunk);
            while !complete {
                chunk.clear();
                match read_window(&mut reader, &mut chunk, patience) {
                    Window::Read => complete = chunk.last() == Some(&b'\n'),
                    other => {
                        if matches!(other, Window::Stalled) {
                            worker.stall();
                        }
                        capture.finish(Err(lost(&worker.role, worker.why())));
                        break 'lines;
                    }
                }
            }
            capture.finish(Ok(head));
            if !reader.buffer().contains(&b'\n') {
                client.flush();
            }
            continue;
        }
        let mut out = lock(&client.out);
        loop {
            let flush = complete && !reader.buffer().contains(&b'\n');
            if !client.put(&mut out, &chunk, flush) {
                let _ = reader.get_ref().shutdown(Shutdown::Both);
            }
            if complete {
                break;
            }
            chunk.clear();
            match read_window(&mut reader, &mut chunk, patience) {
                Window::Read => complete = chunk.last() == Some(&b'\n'),
                other => {
                    if matches!(other, Window::Stalled) {
                        worker.stall();
                    }
                    client.put(&mut out, b"\n", true);
                    break 'lines;
                }
            }
        }
    }
    let unanswered = pending.close();
    if unanswered.is_empty() {
        return;
    }
    let how = worker.why();
    for slot in unanswered {
        let error = lost(&worker.role, how.clone());
        match slot.capture {
            Some(capture) => capture.finish(Err(error)),
            None => client.respond(slot.id.as_ref(), Err(error)),
        }
    }
}

enum Sent {
    Queued,
    Back(Slot),
    Duplicate(Slot),
}

enum Refusal {
    Missing(Slot),
    Taken(Slot),
    Answer(StructuredDiagnostic),
}

fn duplicate(slot: &Slot) -> StructuredDiagnostic {
    let which = slot.id.as_ref().map_or_else(
        || "an id-less request".to_string(),
        |id| format!("request id {id}"),
    );
    diag(
        Code::RpcParams,
        format!(
            "{which} is already in flight on this session; wait for its answer or use another id"
        ),
    )
}

struct Link {
    worker: Arc<Worker>,
    writer: BufWriter<UnixStream>,
    pending: Arc<Pending>,
    reader: Option<JoinHandle<()>>,
    dirty: bool,
}

impl Link {
    fn open(worker: Arc<Worker>, client: &Arc<Client>) -> Result<Self, StructuredDiagnostic> {
        let (mine, theirs) = UnixStream::pair().map_err(io_err(Code::SocketAccept))?;
        worker.hand_over(&theirs)?;
        drop(theirs);
        let incoming = mine.try_clone().map_err(io_err(Code::SocketAccept))?;
        let pending = Arc::new(Pending::default());
        let reader = {
            let (client, worker, pending) = (
                Arc::clone(client),
                Arc::clone(&worker),
                Arc::clone(&pending),
            );
            thread::Builder::new()
                .spawn(move || forward(incoming, &client, &worker, &pending))
                .map_err(io_err(Code::RpcThread))?
        };
        Ok(Self {
            worker,
            writer: BufWriter::with_capacity(CHANNEL_BUFFER, mine),
            pending,
            reader: Some(reader),
            dirty: false,
        })
    }

    fn send(&mut self, slot: Slot, raw: &[u8]) -> Sent {
        if self.worker.gone() {
            return Sent::Back(slot);
        }
        if slot.has_policy {
            self.worker.given_policy.store(true, Ordering::SeqCst);
        }
        match self.pending.push(slot) {
            Err(Refused::Closed(slot)) => return Sent::Back(slot),
            Err(Refused::Duplicate(slot)) => return Sent::Duplicate(slot),
            Ok(()) => {}
        }
        self.dirty = true;
        let sent = self
            .writer
            .write_all(raw)
            .and_then(|()| self.writer.write_all(b"\n"));
        if sent.is_err() {
            let _ = self.writer.get_ref().shutdown(Shutdown::Both);
        }
        Sent::Queued
    }

    fn is_dead(&self) -> bool {
        self.pending.is_closed()
    }

    fn flush(&mut self) {
        if std::mem::take(&mut self.dirty) && self.writer.flush().is_err() {
            let _ = self.writer.get_ref().shutdown(Shutdown::Both);
        }
    }

    fn close(mut self) {
        self.flush();
        let _ = self.writer.get_ref().shutdown(Shutdown::Write);
        if let Some(reader) = self.reader.take() {
            let _ = reader.join();
        }
    }
}

struct Conn {
    monitor: Monitor,
    client: Arc<Client>,
    sessions: HashMap<String, Link>,
    helper: Option<Link>,
}

impl Conn {
    fn handle(&mut self, arrival: Arrival) -> ControlFlow<()> {
        match arrival.line {
            Ok(_) if arrival.blank => {}
            Ok(line) => self.route(line, arrival.raw),
            Err(error) => self.client.respond(None, Err(error)),
        }
        if self.client.is_broken() {
            return ControlFlow::Break(());
        }
        if arrival.drained {
            self.flush_links();
        }
        ControlFlow::Continue(())
    }

    fn flush_links(&mut self) {
        self.sessions
            .values_mut()
            .chain(self.helper.as_mut())
            .for_each(Link::flush);
        self.sessions.retain(|_, link| !link.is_dead());
    }

    fn finish(&mut self) {
        for (_, link) in self.sessions.drain() {
            link.close();
        }
        if let Some(link) = self.helper.take() {
            link.close();
        }
        self.client.flush();
    }

    fn route(&mut self, line: &str, raw: &[u8]) {
        let envelope = match frame::parse_request::<Envelope>(Ok(line)) {
            Ok(envelope) => envelope,
            Err(error) => return self.client.respond(None, Err(error)),
        };
        let id = match envelope.id() {
            Ok(id) => id,
            Err(error) => return self.client.respond(None, Err(error)),
        };
        match envelope.method.as_str() {
            "exec" => self.exec(&envelope, id, line, raw),
            "session.snapshot" => self.snapshot(&envelope, id, raw),
            "session.create" | "session.restore" => self.create(&envelope, id, line),
            "session.fork" => self.fork(&envelope, id, line),
            "session.close" => self.close(&envelope, id),
            "session.schemas" => self.schemas(id, raw),
            other => self.client.respond(
                id.as_ref(),
                Err(diag(Code::RpcMethod, format!("unknown method `{other}`"))),
            ),
        }
    }

    fn deliver(&mut self, sid: &str, slot: Slot, raw: &[u8]) -> Result<(), Refusal> {
        self.send_with(Some(sid), slot, raw)
    }

    fn send_with(&mut self, sid: Option<&str>, mut slot: Slot, raw: &[u8]) -> Result<(), Refusal> {
        for _ in 0..2 {
            let link = sid.map_or(self.helper.as_mut(), |s| self.sessions.get_mut(s));
            if let Some(link) = link {
                match link.send(slot, raw) {
                    Sent::Queued => return Ok(()),
                    Sent::Duplicate(held) => return Err(Refusal::Taken(held)),
                    Sent::Back(back) => slot = back,
                }
            }
            let worker = match sid {
                Some(s) => {
                    self.sessions.remove(s);
                    let Some(worker) = self.monitor.lookup(s) else {
                        return Err(Refusal::Missing(slot));
                    };
                    worker
                }
                None => {
                    self.helper = None;
                    self.monitor.helper().map_err(Refusal::Answer)?
                }
            };
            let link = Link::open(worker, &self.client).map_err(Refusal::Answer)?;
            if let Some(s) = sid {
                self.sessions.insert(s.to_string(), link);
            } else {
                self.helper = Some(link);
            }
        }
        let role = sid.map_or(Role::Helper, |s| Role::Session(s.to_string()));
        Err(Refusal::Answer(lost(&role, None)))
    }

    fn answer_refusal(&self, id: Option<&Value>, sid: &str, refusal: Refusal) {
        let error = match refusal {
            Refusal::Answer(error) => error,
            Refusal::Taken(held) => duplicate(&held),
            Refusal::Missing(_) => not_found(sid),
        };
        self.client.respond(id, Err(error));
    }

    fn relay<T: serde::de::DeserializeOwned>(
        &mut self,
        envelope: &Envelope,
        id: Option<&Value>,
        raw: &[u8],
    ) -> Option<(String, bool, Slot)> {
        let route = envelope
            .route()
            .map_err(|e| self.client.respond(id, Err(e)))
            .ok()?;
        let Some(sid) = route.session_id else {
            self.refuse_unaddressed::<T>(envelope, id);
            return None;
        };
        match self.deliver(&sid, Slot::relay(id.cloned(), route.has_policy), raw) {
            Ok(()) => None,
            Err(Refusal::Missing(slot)) => Some((sid, route.auto_create, slot)),
            Err(other) => {
                self.answer_refusal(id, &sid, other);
                None
            }
        }
    }

    fn checked_params<T: serde::de::DeserializeOwned>(
        &self,
        envelope: &Envelope,
        id: Option<&Value>,
    ) -> Option<T> {
        envelope
            .params::<T>()
            .and_then(|p| envelope.route().map(|_| p))
            .map_err(|e| self.client.respond(id, Err(e)))
            .ok()
    }

    fn refuse_unaddressed<T: serde::de::DeserializeOwned>(
        &self,
        envelope: &Envelope,
        id: Option<&Value>,
    ) {
        let error = envelope
            .params::<T>()
            .err()
            .unwrap_or_else(|| diag(Code::RpcParams, "session_id must be a string"));
        self.client.respond(id, Err(error));
    }

    fn refuse_missing<T: serde::de::DeserializeOwned>(
        &self,
        envelope: &Envelope,
        id: Option<&Value>,
        sid: &str,
    ) {
        let error = envelope
            .params::<T>()
            .err()
            .unwrap_or_else(|| not_found(sid));
        self.client.respond(id, Err(error));
    }

    fn exec(&mut self, envelope: &Envelope, id: Option<Value>, line: &str, raw: &[u8]) {
        let Some((sid, auto_create, slot)) = self.relay::<ExecParams>(envelope, id.as_ref(), raw)
        else {
            return;
        };
        if !auto_create {
            return self.refuse_missing::<ExecParams>(envelope, id.as_ref(), &sid);
        }
        let (claimed, floor) = match self.monitor.claim(&sid) {
            Ok(claimed) => claimed,
            Err(refusal) => return self.client.respond(id.as_ref(), Err(refusal)),
        };
        if claimed {
            let granted = self.monitor.0.limits.defaults();
            let order = Order::Birth {
                sid: sid.clone(),
                line: line.to_string(),
                idle_secs: granted.idle_secs,
                floor,
            };
            if let Err(refusal) =
                self.monitor
                    .start_worker(sid.clone(), None, granted, &order, None, id.as_ref())
            {
                self.client.line(&refusal, true);
                return;
            }
        }
        if let Err(refusal) = self.deliver(&sid, slot, raw) {
            self.answer_refusal(id.as_ref(), &sid, refusal);
        }
    }

    fn snapshot(&mut self, envelope: &Envelope, id: Option<Value>, raw: &[u8]) {
        let Some((sid, _, _)) = self.relay::<SessionIdParams>(envelope, id.as_ref(), raw) else {
            return;
        };
        self.refuse_missing::<SessionIdParams>(envelope, id.as_ref(), &sid);
    }

    fn create(&mut self, envelope: &Envelope, id: Option<Value>, line: &str) {
        let request: LimitRequest = match envelope.params() {
            Ok(request) => request,
            Err(error) => return self.client.respond(id.as_ref(), Err(error)),
        };
        let granted = match self
            .monitor
            .0
            .limits
            .grant_new(request.memory_mb, request.idle_secs)
        {
            Ok(granted) => granted,
            Err(error) => return self.client.respond(id.as_ref(), Err(error)),
        };
        let sid = match self.monitor.allocate() {
            Ok(sid) => sid,
            Err(refusal) => return self.client.respond(id.as_ref(), Err(refusal)),
        };
        let order = Order::Birth {
            sid: sid.clone(),
            line: line.to_string(),
            idle_secs: granted.idle_secs,
            floor: None,
        };
        let reply = match self
            .monitor
            .start_worker(sid, None, granted, &order, None, id.as_ref())
        {
            Ok((_, reply)) => reply.into_bytes(),
            Err(refusal) => refusal,
        };
        self.client.line(&reply, true);
    }

    fn fork(&mut self, envelope: &Envelope, id: Option<Value>, line: &str) {
        let Some(params) = self.checked_params::<ForkParams>(envelope, id.as_ref()) else {
            return;
        };
        let Some(parent) = self.monitor.lookup(&params.session_id) else {
            let error = not_found(&params.session_id);
            return self.client.respond(id.as_ref(), Err(error));
        };
        if let Some(refusal) = self.monitor.full(&lock(&self.monitor.0.table)) {
            return self.client.respond(id.as_ref(), Err(refusal));
        }
        let granted = match self.monitor.0.limits.grant_fork(
            parent.granted,
            params.memory_mb,
            params.idle_secs,
        ) {
            Ok(granted) => granted,
            Err(error) => return self.client.respond(id.as_ref(), Err(error)),
        };
        let Some(ticket) = parent.admit_fork() else {
            let error = diag(
                Code::SessionBusy,
                format!(
                    "{MAX_OUTSTANDING} forks of this session are already in flight; retry when one finishes"
                ),
            );
            return self.client.respond(id.as_ref(), Err(error));
        };
        let (sender, receiver) = mpsc::channel();
        let mut capture = Capture {
            sender,
            revoke: None,
            _ticket: Some(ticket),
        };
        let mut skipped = 0;
        let token = loop {
            let token = self.monitor.token();
            capture.revoke = Some((Arc::clone(&parent), token.clone()));
            let order = ForkOrder {
                session_id: params.session_id.clone(),
                isolated: params.isolated,
                token: token.clone(),
            };
            let request = serde_json::to_vec(&crate::protocol::RpcRequest {
                id: Some(Value::String(token.clone())),
                method: "worker.fork".to_string(),
                params: serde_json::to_value(order).unwrap_or_default(),
            })
            .unwrap_or_default();
            let slot = Slot {
                id: Some(Value::String(token.clone())),
                capture: Some(capture),
                has_policy: false,
            };
            match self.deliver(&params.session_id, slot, &request) {
                Ok(()) => break token,
                Err(Refusal::Taken(held)) => match held.capture {
                    Some(back) if skipped < MAX_TOKEN_SKIPS => {
                        capture = back;
                        skipped += 1;
                    }
                    _ => return self.client.respond(id.as_ref(), Err(duplicate(&held))),
                },
                Err(refusal) => {
                    return self.answer_refusal(id.as_ref(), &params.session_id, refusal);
                }
            }
        };
        let Ok((parent_end, child_end)) = UnixStream::pair() else {
            let error = diag(Code::Snapshot, "cannot open a pipe for the copy");
            return self.client.respond(id.as_ref(), Err(error));
        };
        let handoff = Order::Handoff { token };
        if let Err(error) = parent.tell(&handoff, Some(parent_end.as_fd())) {
            return self.client.respond(id.as_ref(), Err(error));
        }
        drop(parent_end);
        if let Some(link) = self.sessions.get_mut(&params.session_id) {
            link.flush();
        }
        let sid = match self.monitor.allocate() {
            Ok(sid) => sid,
            Err(refusal) => return self.client.respond(id.as_ref(), Err(refusal)),
        };
        let isolated = params.isolated.then_some(params.session_id);
        let adopt = Order::Adopt {
            sid: sid.clone(),
            line: line.to_string(),
            idle_secs: granted.idle_secs,
            ceiling: parent.ceiling.get().cloned(),
        };
        let adopted = self.monitor.start_worker(
            sid,
            isolated,
            granted,
            &adopt,
            Some(child_end.as_fd()),
            id.as_ref(),
        );
        drop(child_end);
        let reply = match adopted {
            Ok((_, reply)) => {
                let _ = receiver.recv();
                reply.into_bytes()
            }
            Err(refusal) => refusal,
        };
        self.client.line(&reply, true);
    }

    fn close(&mut self, envelope: &Envelope, id: Option<Value>) {
        let Some(params) = self.checked_params::<SessionIdParams>(envelope, id.as_ref()) else {
            return;
        };
        let released = self
            .monitor
            .lookup(&params.session_id)
            .and_then(|worker| self.monitor.release(&worker));
        let Some(released) = released else {
            let error = not_found(&params.session_id);
            return self.client.respond(id.as_ref(), Err(error));
        };
        let mut links: Vec<Link> = released
            .iter()
            .filter_map(|worker| {
                worker
                    .role
                    .session_id()
                    .and_then(|sid| self.sessions.remove(sid))
            })
            .collect();
        links.iter_mut().for_each(Link::flush);
        self.flush_links();
        for worker in &released {
            worker.dismiss();
        }
        let closed: Vec<&str> = released
            .iter()
            .filter_map(|worker| worker.role.session_id())
            .collect();
        let grace = Duration::from_millis(self.monitor.0.close_grace_ms.load(Ordering::Relaxed));
        let end = Instant::now() + grace;
        let still_running: Vec<&str> = released
            .iter()
            .filter(|worker| {
                let left = end.saturating_duration_since(Instant::now());
                let timed_out = worker.life.describe(left).is_none();
                if timed_out {
                    worker.life.terminate();
                }
                timed_out
            })
            .filter_map(|worker| worker.role.session_id())
            .collect();
        drop(links);
        let mut result = serde_json::json!({ "closed": closed });
        if !still_running.is_empty() {
            result["still_running"] = serde_json::json!(still_running);
        }
        self.client.respond(id.as_ref(), Ok(result));
    }

    fn schemas(&mut self, id: Option<Value>, raw: &[u8]) {
        if let Err(refusal) = self.send_with(None, Slot::relay(id.clone(), false), raw) {
            self.answer_refusal(id.as_ref(), "", refusal);
        }
    }
}

#[cfg(test)]
#[path = "../../tests/unit/monitor/connection.rs"]
mod tests;
