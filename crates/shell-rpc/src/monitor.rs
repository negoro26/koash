use std::collections::{BTreeMap, HashMap, VecDeque};
use std::io::{BufRead, BufReader, BufWriter, Read, Write};
use std::net::Shutdown;
use std::ops::ControlFlow;
use std::os::fd::{AsFd, OwnedFd};
use std::os::unix::net::UnixStream;
use std::os::unix::process::{CommandExt, ExitStatusExt};
use std::path::Path;
use std::process::{Child, Command, ExitStatus, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, AtomicUsize, Ordering};
use std::sync::mpsc;
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use nix::errno::Errno;
use nix::fcntl::{FcntlArg, fcntl};
use serde::Deserialize;
use serde::de::IgnoredAny;
use serde_json::Value;
use shell_value::{Code, StructuredDiagnostic};

use crate::frame::{self, Arrival};
use crate::link::{self, Order};
use crate::protocol::{
    Envelope, ExecParams, ForkParams, RpcResponse, SessionIdParams, answer_id, diag, io_err,
    not_found,
};
use crate::socket;

const MAX_CONNECTIONS: usize = 64;
const ACCEPT_BACKOFF: Duration = Duration::from_millis(50);
const CHANNEL_BUFFER: usize = 64 * 1024;
const EXIT_GRACE: Duration = Duration::from_millis(500);
const DESCRIPTOR_TABLE: i32 = 4096;
pub(crate) const MAX_WORKER_LINE: usize = 128 * 1024 * 1024;
const LINE_START: u64 = 64 * 1024;

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

fn response_line(id: Option<&Value>, result: Result<Value, StructuredDiagnostic>) -> Vec<u8> {
    let response = match result {
        Ok(result) => RpcResponse::Ok { id, result },
        Err(error) => RpcResponse::Err { id, error },
    };
    let mut line = serde_json::to_vec(&response).unwrap_or_default();
    line.push(b'\n');
    line
}

fn describe(status: std::io::Result<ExitStatus>) -> String {
    match status {
        Ok(status) => match (status.signal(), status.code()) {
            (Some(signal), _) => format!("was killed by signal {signal}"),
            (None, Some(code)) => format!("exited with status {code}"),
            (None, None) => "ended".to_string(),
        },
        Err(e) => format!("could not be waited for: {e}"),
    }
}

fn lost(sid: &str, how: Option<String>) -> StructuredDiagnostic {
    let how = how.unwrap_or_else(|| "closed its connection".to_string());
    diag(
        Code::SessionLost,
        format!("the worker of session `{sid}` {how} before it answered"),
    )
}

enum Verdict {
    Succeeded,
    Failed,
    Unreadable,
}

fn verdict(line: &[u8]) -> Verdict {
    #[derive(Deserialize)]
    struct Reply {
        error: Option<IgnoredAny>,
        result: Option<IgnoredAny>,
    }
    match serde_json::from_slice::<Reply>(line) {
        Ok(Reply { error: Some(_), .. }) => Verdict::Failed,
        Ok(Reply {
            result: Some(_), ..
        }) => Verdict::Succeeded,
        _ => Verdict::Unreadable,
    }
}

fn read_capped(reader: &mut impl BufRead, cap: usize) -> std::io::Result<Option<Vec<u8>>> {
    let mut line = Vec::new();
    let read = reader.take(cap as u64 + 1).read_until(b'\n', &mut line)?;
    if read == 0 {
        return Ok(None);
    }
    if line.len() > cap {
        return Err(std::io::Error::other("line over the limit"));
    }
    Ok(Some(line))
}

#[derive(Default)]
struct Exit {
    dead: AtomicBool,
    how: Mutex<Option<String>>,
    ended: Condvar,
}

impl Exit {
    fn mark_dead(&self) {
        self.dead.store(true, Ordering::SeqCst);
    }

    fn finish(&self, how: String) {
        *lock(&self.how) = Some(how);
        self.ended.notify_all();
    }

    fn gone(&self) -> bool {
        self.dead.load(Ordering::SeqCst)
    }

    fn describe(&self, grace: Duration) -> Option<String> {
        let held = lock(&self.how);
        let (held, _) = self
            .ended
            .wait_timeout_while(held, grace, |how| how.is_none())
            .unwrap_or_else(PoisonError::into_inner);
        held.clone()
    }
}

struct Worker {
    sid: String,
    parent: Option<String>,
    line_cap: usize,
    orders: Mutex<UnixStream>,
    replies: Mutex<BufReader<UnixStream>>,
    overran: AtomicBool,
    exit: Exit,
}

impl Worker {
    fn why(&self) -> Option<String> {
        if self.overran.load(Ordering::SeqCst) {
            return Some(format!(
                "sent a line over the monitor's {} byte limit and was ended",
                self.line_cap
            ));
        }
        self.exit.describe(EXIT_GRACE)
    }

    fn overrun(&self) {
        self.overran.store(true, Ordering::SeqCst);
        self.dismiss();
    }

    fn ask(&self, order: &Order) -> Result<String, StructuredDiagnostic> {
        let mut replies = lock(&self.replies);
        link::send(&lock(&self.orders), order, None).map_err(|_| lost(&self.sid, self.why()))?;
        match read_capped(&mut *replies, self.line_cap) {
            Ok(Some(line)) => String::from_utf8(line).map_err(|_| lost(&self.sid, None)),
            Ok(None) => Err(lost(&self.sid, self.why())),
            Err(_) => {
                self.overrun();
                Err(lost(&self.sid, self.why()))
            }
        }
    }

    fn hand_over(&self, stream: &UnixStream) -> Result<(), StructuredDiagnostic> {
        link::send(&lock(&self.orders), &Order::Channel, Some(stream.as_fd()))
            .map_err(|_| lost(&self.sid, self.why()))
    }

    fn tell(&self, order: &Order) {
        let _ = link::send(&lock(&self.orders), order, None);
    }

    fn dismiss(&self) {
        let _ = lock(&self.orders).shutdown(Shutdown::Both);
    }
}

enum Entry {
    Starting,
    Live(Arc<Worker>),
}

struct Shared {
    line_cap: usize,
    table: Mutex<BTreeMap<String, Entry>>,
    settled: Condvar,
    next_id: AtomicU64,
    helper: Mutex<Option<Arc<Worker>>>,
}

#[derive(Clone)]
struct Monitor(Arc<Shared>);

impl Monitor {
    fn start() -> Result<Self, StructuredDiagnostic> {
        if let Ok(fd) = fcntl(0, FcntlArg::F_DUPFD_CLOEXEC(DESCRIPTOR_TABLE)) {
            let _ = nix::unistd::close(fd);
        }
        let monitor = Self::with(MAX_WORKER_LINE);
        monitor.helper()?;
        Ok(monitor)
    }

    fn with(line_cap: usize) -> Self {
        Self(Arc::new(Shared {
            line_cap,
            table: Mutex::new(BTreeMap::new()),
            settled: Condvar::new(),
            next_id: AtomicU64::new(1),
            helper: Mutex::new(None),
        }))
    }

    fn helper(&self) -> Result<Arc<Worker>, StructuredDiagnostic> {
        let mut slot = lock(&self.0.helper);
        if let Some(worker) = slot.as_ref().filter(|worker| !worker.exit.gone()) {
            return Ok(Arc::clone(worker));
        }
        let worker = self.spawn(String::new(), None).map_err(spawn_failure)?;
        worker.ask(&Order::Janitor)?;
        *slot = Some(Arc::clone(&worker));
        Ok(worker)
    }

    fn worker(
        &self,
        sid: String,
        parent: Option<String>,
    ) -> std::io::Result<(Arc<Worker>, UnixStream)> {
        let (mine, theirs) = UnixStream::pair()?;
        let worker = Arc::new(Worker {
            sid,
            parent,
            line_cap: self.0.line_cap,
            replies: Mutex::new(BufReader::new(mine.try_clone()?)),
            orders: Mutex::new(mine),
            overran: AtomicBool::new(false),
            exit: Exit::default(),
        });
        Ok((worker, theirs))
    }

    fn spawn(&self, sid: String, parent: Option<String>) -> std::io::Result<Arc<Worker>> {
        let (worker, theirs) = self.worker(sid, parent)?;
        let (handoff, arrival) = mpsc::channel::<Child>();
        let watcher = Arc::clone(&worker);
        let monitor = self.clone();
        thread::Builder::new().spawn(move || {
            if let Ok(mut child) = arrival.recv() {
                let status = child.wait();
                watcher.exit.mark_dead();
                let how = describe(status);
                monitor.retire(&watcher);
                watcher.exit.finish(how);
            }
        })?;
        let _ = handoff.send(start_process(theirs)?);
        Ok(worker)
    }

    fn retire(&self, worker: &Arc<Worker>) {
        let orphans = {
            let mut table = lock(&self.0.table);
            let mine = matches!(
                table.get(&worker.sid),
                Some(Entry::Live(held)) if Arc::ptr_eq(held, worker)
            );
            let mut orphans = Vec::new();
            if mine {
                table.remove(&worker.sid);
                let mut gone = vec![worker.sid.clone()];
                while let Some(parent) = gone.pop() {
                    for (sid, entry) in table.iter() {
                        if let Entry::Live(child) = entry
                            && child.parent.as_deref() == Some(parent.as_str())
                        {
                            orphans.push(Arc::clone(child));
                            gone.push(sid.clone());
                        }
                    }
                }
            }
            self.0.settled.notify_all();
            orphans
        };
        for child in orphans {
            child.tell(&Order::Orphaned);
        }
    }

    fn lookup(&self, sid: &str) -> Option<Arc<Worker>> {
        let mut table = lock(&self.0.table);
        loop {
            match table.get(sid) {
                Some(Entry::Live(worker)) => return Some(Arc::clone(worker)),
                Some(Entry::Starting) => {
                    table = self
                        .0
                        .settled
                        .wait(table)
                        .unwrap_or_else(PoisonError::into_inner);
                }
                None => return None,
            }
        }
    }

    fn claim(&self, sid: &str) -> bool {
        let mut table = lock(&self.0.table);
        loop {
            match table.get(sid) {
                None => {
                    table.insert(sid.to_string(), Entry::Starting);
                    return true;
                }
                Some(Entry::Live(_)) => return false,
                Some(Entry::Starting) => {
                    table = self
                        .0
                        .settled
                        .wait(table)
                        .unwrap_or_else(PoisonError::into_inner);
                }
            }
        }
    }

    fn allocate(&self) -> String {
        let mut table = lock(&self.0.table);
        loop {
            let sid = format!("sess-{}", self.0.next_id.fetch_add(1, Ordering::Relaxed));
            if !table.contains_key(&sid) {
                table.insert(sid.clone(), Entry::Starting);
                return sid;
            }
        }
    }

    fn settle(&self, sid: &str, worker: Option<&Arc<Worker>>) -> bool {
        let mut table = lock(&self.0.table);
        let alive = worker.filter(|worker| !worker.exit.gone());
        match alive {
            Some(worker) => table.insert(sid.to_string(), Entry::Live(Arc::clone(worker))),
            None => table.remove(sid),
        };
        self.0.settled.notify_all();
        alive.is_some() || worker.is_none()
    }

    fn start_worker(
        &self,
        sid: String,
        parent: Option<String>,
        order: &Order,
        id: Option<&Value>,
    ) -> Result<(Arc<Worker>, String), Vec<u8>> {
        let refuse = |error: StructuredDiagnostic| {
            self.settle(&sid, None);
            response_line(id, Err(error))
        };
        let worker = self
            .spawn(sid.clone(), parent)
            .map_err(|e| refuse(spawn_failure(e)))?;
        let line = worker.ask(order).map_err(|e| {
            worker.dismiss();
            refuse(e)
        })?;
        match verdict(line.as_bytes()) {
            Verdict::Succeeded => {}
            Verdict::Failed => {
                worker.dismiss();
                self.settle(&sid, None);
                return Err(line.into_bytes());
            }
            Verdict::Unreadable => {
                worker.dismiss();
                return Err(refuse(lost(
                    &sid,
                    Some("sent an unreadable reply".to_string()),
                )));
            }
        }
        if !self.settle(&sid, Some(&worker)) {
            return Err(response_line(id, Err(lost(&sid, worker.why()))));
        }
        Ok((worker, line))
    }

    fn serve<R: Read, W: Write + Send + 'static>(
        &self,
        reader: R,
        writer: W,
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
        conn.finish();
        read
    }
}

#[expect(
    clippy::disallowed_methods,
    reason = "the monitor starts its own binary as a session worker; there is no session, policy or user command to funnel"
)]
fn start_process(control: UnixStream) -> std::io::Result<Child> {
    Command::new("/proc/self/exe")
        .arg0("koa")
        .arg("--worker")
        .stdin(Stdio::from(OwnedFd::from(control)))
        .stdout(Stdio::null())
        .spawn()
}

fn spawn_failure(e: std::io::Error) -> StructuredDiagnostic {
    StructuredDiagnostic::from_io(Code::Spawn, &e, None)
}

struct Client {
    out: Mutex<BufWriter<Box<dyn Write + Send>>>,
    broken: AtomicBool,
}

impl Client {
    fn line(&self, bytes: &[u8], flush: bool) -> bool {
        if self.broken.load(Ordering::Relaxed) {
            return false;
        }
        let mut out = lock(&self.out);
        let written = out
            .write_all(bytes)
            .and_then(|()| if flush { out.flush() } else { Ok(()) });
        if written.is_err() {
            self.broken.store(true, Ordering::Relaxed);
        }
        written.is_ok()
    }

    fn respond(&self, id: Option<&Value>, result: Result<Value, StructuredDiagnostic>) {
        self.line(&response_line(id, result), true);
    }

    fn flush(&self) {
        let _ = lock(&self.out).flush();
    }

    fn is_broken(&self) -> bool {
        self.broken.load(Ordering::Relaxed)
    }
}

struct Slot {
    id: Option<Value>,
    capture: Option<mpsc::Sender<Result<Vec<u8>, StructuredDiagnostic>>>,
}

impl Slot {
    fn relay(id: Option<Value>) -> Self {
        Self { id, capture: None }
    }
}

#[derive(Default)]
struct Queue {
    slots: VecDeque<Slot>,
    closed: bool,
}

#[derive(Default)]
struct Pending(Mutex<Queue>);

impl Pending {
    fn push(&self, slot: Slot) -> Result<(), Slot> {
        let mut queue = lock(&self.0);
        if queue.closed {
            return Err(slot);
        }
        queue.slots.push_back(slot);
        Ok(())
    }

    fn answered(&self, id: &Option<Value>) -> Option<Slot> {
        let mut queue = lock(&self.0);
        let at = queue.slots.iter().position(|held| held.id == *id)?;
        queue.slots.remove(at)
    }

    fn close(&self) -> VecDeque<Slot> {
        let mut queue = lock(&self.0);
        queue.closed = true;
        std::mem::take(&mut queue.slots)
    }
}

fn relay(client: &Client, chunk: &[u8], last: bool, drained: bool) -> bool {
    client.line(chunk, last && drained)
}

fn forward(stream: UnixStream, client: &Client, worker: &Worker, pending: &Pending) {
    let mut reader = BufReader::with_capacity(CHANNEL_BUFFER, stream);
    let mut chunk = Vec::new();
    'lines: loop {
        chunk.clear();
        match reader
            .by_ref()
            .take(LINE_START)
            .read_until(b'\n', &mut chunk)
        {
            Ok(0) | Err(_) => break,
            Ok(_) => {}
        }
        let mut complete = chunk.last() == Some(&b'\n');
        let captured = answer_id(&chunk).and_then(|id| pending.answered(&id));
        if let Some(Slot {
            capture: Some(sender),
            ..
        }) = captured
        {
            let mut whole = std::mem::take(&mut chunk);
            let mut over = false;
            let mut ended = false;
            while !complete && !over && !ended {
                over = whole.len() > worker.line_cap;
                match reader
                    .by_ref()
                    .take(LINE_START)
                    .read_until(b'\n', &mut whole)
                {
                    _ if over => {}
                    Ok(0) | Err(_) => ended = true,
                    Ok(_) => complete = whole.last() == Some(&b'\n'),
                }
            }
            if over {
                worker.overrun();
            }
            if over || ended {
                let _ = sender.send(Err(lost(&worker.sid, worker.why())));
                break 'lines;
            }
            let _ = sender.send(Ok(whole));
            continue;
        }
        loop {
            let drained = reader.buffer().is_empty();
            if !relay(client, &chunk, complete, drained) {
                let _ = reader.get_ref().shutdown(Shutdown::Both);
            }
            if complete {
                break;
            }
            chunk.clear();
            match reader
                .by_ref()
                .take(LINE_START)
                .read_until(b'\n', &mut chunk)
            {
                Ok(0) | Err(_) => break 'lines,
                Ok(_) => complete = chunk.last() == Some(&b'\n'),
            }
        }
    }
    let unanswered = pending.close();
    if unanswered.is_empty() {
        return;
    }
    let how = worker.why();
    for slot in unanswered {
        let error = lost(&worker.sid, how.clone());
        match slot.capture {
            Some(sender) => drop(sender.send(Err(error))),
            None => client.respond(slot.id.as_ref(), Err(error)),
        }
    }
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

    fn send(&mut self, slot: Slot, raw: &[u8]) -> Result<(), Slot> {
        if self.worker.exit.gone() {
            return Err(slot);
        }
        self.pending.push(slot)?;
        self.dirty = true;
        let sent = self
            .writer
            .write_all(raw)
            .and_then(|()| self.writer.write_all(b"\n"));
        if sent.is_err() {
            let _ = self.writer.get_ref().shutdown(Shutdown::Both);
        }
        Ok(())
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
            "session.create" | "session.restore" => self.create(id, line),
            "session.fork" => self.fork(&envelope, id, line, raw),
            "session.schemas" => self.schemas(id, raw),
            other => self.client.respond(
                id.as_ref(),
                Err(diag(Code::RpcMethod, format!("unknown method `{other}`"))),
            ),
        }
    }

    fn refuse(&self, slot: &Slot, error: StructuredDiagnostic) {
        if slot.capture.is_none() {
            self.client.respond(slot.id.as_ref(), Err(error));
        }
    }

    fn deliver(&mut self, sid: &str, mut slot: Slot, raw: &[u8]) -> Result<(), Slot> {
        for _ in 0..2 {
            if let Some(link) = self.sessions.get_mut(sid) {
                match link.send(slot, raw) {
                    Ok(()) => return Ok(()),
                    Err(back) => slot = back,
                }
            }
            self.sessions.remove(sid);
            let Some(worker) = self.monitor.lookup(sid) else {
                return Err(slot);
            };
            match Link::open(worker, &self.client) {
                Ok(link) => {
                    self.sessions.insert(sid.to_string(), link);
                }
                Err(error) => {
                    self.refuse(&slot, error);
                    return Ok(());
                }
            }
        }
        self.refuse(&slot, lost(sid, None));
        Ok(())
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
        let route = envelope.route();
        let Some(sid) = route.session_id else {
            return self.refuse_unaddressed::<ExecParams>(envelope, id.as_ref());
        };
        let Err(slot) = self.deliver(&sid, Slot::relay(id.clone()), raw) else {
            return;
        };
        if !route.auto_create {
            return self.refuse_missing::<ExecParams>(envelope, id.as_ref(), &sid);
        }
        if self.monitor.claim(&sid) {
            let order = Order::Birth {
                sid: sid.clone(),
                line: line.to_string(),
            };
            if let Err(refusal) = self
                .monitor
                .start_worker(sid.clone(), None, &order, id.as_ref())
            {
                self.client.line(&refusal, true);
                return;
            }
        }
        if self.deliver(&sid, slot, raw).is_err() {
            self.client.respond(id.as_ref(), Err(not_found(&sid)));
        }
    }

    fn snapshot(&mut self, envelope: &Envelope, id: Option<Value>, raw: &[u8]) {
        let Some(sid) = envelope.route().session_id else {
            return self.refuse_unaddressed::<SessionIdParams>(envelope, id.as_ref());
        };
        if self.deliver(&sid, Slot::relay(id.clone()), raw).is_err() {
            self.refuse_missing::<SessionIdParams>(envelope, id.as_ref(), &sid);
        }
    }

    fn create(&mut self, id: Option<Value>, line: &str) {
        let sid = self.monitor.allocate();
        let order = Order::Birth {
            sid: sid.clone(),
            line: line.to_string(),
        };
        let reply = match self.monitor.start_worker(sid, None, &order, id.as_ref()) {
            Ok((_, reply)) => reply.into_bytes(),
            Err(refusal) => refusal,
        };
        self.client.line(&reply, true);
    }

    fn fork(&mut self, envelope: &Envelope, id: Option<Value>, line: &str, raw: &[u8]) {
        let params = match envelope.params::<ForkParams>() {
            Ok(params) => params,
            Err(error) => return self.client.respond(id.as_ref(), Err(error)),
        };
        let (sender, receiver) = mpsc::channel();
        let slot = Slot {
            id: id.clone(),
            capture: Some(sender),
        };
        if self.deliver(&params.session_id, slot, raw).is_err() {
            let error = not_found(&params.session_id);
            return self.client.respond(id.as_ref(), Err(error));
        }
        if let Some(link) = self.sessions.get_mut(&params.session_id) {
            link.flush();
        }
        let captured = match receiver.recv() {
            Ok(Ok(captured)) => captured,
            Ok(Err(error)) => return self.client.respond(id.as_ref(), Err(error)),
            Err(_) => {
                let error = lost(&params.session_id, None);
                return self.client.respond(id.as_ref(), Err(error));
            }
        };
        let reply = match verdict(&captured) {
            Verdict::Failed => {
                self.client.line(&captured, true);
                return;
            }
            Verdict::Unreadable => {
                let error = diag(Code::Snapshot, "the worker's fork reply was unreadable");
                return self.client.respond(id.as_ref(), Err(error));
            }
            Verdict::Succeeded => String::from_utf8(captured),
        };
        let Ok(reply) = reply else {
            let error = diag(Code::Snapshot, "the worker's fork reply was unreadable");
            return self.client.respond(id.as_ref(), Err(error));
        };
        let sid = self.monitor.allocate();
        let isolated = params.isolated.then_some(params.session_id);
        let order = Order::Adopt {
            sid: sid.clone(),
            line: line.to_string(),
            reply,
        };
        let adopted = match self
            .monitor
            .start_worker(sid, isolated, &order, id.as_ref())
        {
            Ok((_, adopted)) => adopted.into_bytes(),
            Err(refusal) => refusal,
        };
        self.client.line(&adopted, true);
    }

    fn schemas(&mut self, id: Option<Value>, raw: &[u8]) {
        let mut slot = Slot::relay(id);
        for _ in 0..2 {
            if let Some(link) = self.helper.as_mut() {
                match link.send(slot, raw) {
                    Ok(()) => return,
                    Err(back) => slot = back,
                }
            }
            self.helper = None;
            let opened = self
                .monitor
                .helper()
                .and_then(|worker| Link::open(worker, &self.client));
            match opened {
                Ok(link) => self.helper = Some(link),
                Err(error) => return self.refuse(&slot, error),
            }
        }
        self.refuse(&slot, lost("", None));
    }
}

struct Seat(Arc<AtomicUsize>);

impl Seat {
    fn take(open: &Arc<AtomicUsize>) -> Option<Self> {
        open.try_update(Ordering::AcqRel, Ordering::Acquire, |n| {
            (n < MAX_CONNECTIONS).then_some(n + 1)
        })
        .ok()
        .map(|_| Self(Arc::clone(open)))
    }
}

impl Drop for Seat {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::AcqRel);
    }
}

fn transient_accept(error: &std::io::Error) -> bool {
    matches!(
        error.raw_os_error().map(Errno::from_raw),
        Some(
            Errno::EMFILE
                | Errno::ENFILE
                | Errno::ENOMEM
                | Errno::ENOBUFS
                | Errno::ECONNABORTED
                | Errno::EINTR
                | Errno::EPROTO
        )
    )
}

pub fn serve_stdio() -> Result<(), StructuredDiagnostic> {
    let monitor = Monitor::start()?;
    monitor.serve(std::io::stdin(), std::io::stdout())
}

pub fn serve_socket(socket_path: &Path) -> Result<(), StructuredDiagnostic> {
    let monitor = Monitor::start()?;
    let bound = socket::bind_private(socket_path)?;
    let open = Arc::new(AtomicUsize::new(0));
    for stream in bound.listener.incoming() {
        let stream = match stream {
            Ok(stream) => stream,
            Err(e) if transient_accept(&e) => {
                eprintln!("koa: accept failed, continuing: {e}");
                thread::sleep(ACCEPT_BACKOFF);
                continue;
            }
            Err(e) => return Err(io_err(Code::SocketAccept)(e)),
        };
        if !socket::same_user(&stream) {
            continue;
        }
        let Some(seat) = Seat::take(&open) else {
            continue;
        };
        let monitor = monitor.clone();
        let spawned = thread::Builder::new().spawn(move || {
            let _seat = seat;
            if let Ok(peer) = stream.try_clone() {
                let _ = monitor.serve(peer, stream);
            }
        });
        if let Err(e) = spawned {
            eprintln!("koa: cannot start a connection thread, dropping the connection: {e}");
            thread::sleep(ACCEPT_BACKOFF);
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
