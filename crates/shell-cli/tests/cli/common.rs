#![expect(
    clippy::disallowed_methods,
    reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
)]
use std::error::Error;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::os::unix::process::ExitStatusExt;
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Output, Stdio};
use std::sync::mpsc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

pub const KOA: &str = env!("CARGO_BIN_EXE_koa");

pub type Test = Result<(), Box<dyn Error>>;

pub struct Scratch(pub PathBuf);

impl Scratch {
    pub fn new(name: &str) -> Result<Self, Box<dyn Error>> {
        let dir = std::env::temp_dir().join(format!("koa-cli-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::os::unix::fs::DirBuilderExt::mode(std::fs::DirBuilder::new().recursive(true), 0o700)
            .create(&dir)?;
        Ok(Self(dir.canonicalize()?))
    }
}

impl std::ops::Deref for Scratch {
    type Target = Path;
    fn deref(&self) -> &Path {
        &self.0
    }
}

impl AsRef<Path> for Scratch {
    fn as_ref(&self) -> &Path {
        &self.0
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

pub struct Run {
    pub code: i32,
    pub stdout: String,
    pub stderr: String,
}

impl From<Output> for Run {
    fn from(out: Output) -> Self {
        Self {
            code: out.status.code().unwrap_or(-1),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr: String::from_utf8_lossy(&out.stderr).into_owned(),
        }
    }
}

pub struct KillOnDrop(pub Child);

impl Drop for KillOnDrop {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

pub const REPLY_TIMEOUT: Duration = Duration::from_secs(10);
pub const HEAVY_REPLY_TIMEOUT: Duration = Duration::from_secs(300);

pub const PATH: &str = "/usr/bin:/bin";

pub fn hermetic(program: impl AsRef<OsStr>, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .env_clear()
        .env("PATH", PATH)
        .env("HOME", cwd)
        .env("PWD", cwd)
        .env("LC_ALL", "C")
        .env("TZ", "UTC")
        .env("KOA", KOA)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    if let Some(profile) = std::env::var_os("LLVM_PROFILE_FILE") {
        cmd.env("LLVM_PROFILE_FILE", profile);
    }
    if let Some(cgroups) = std::env::var_os("KOA_SESSION_CGROUPS") {
        cmd.env("KOA_SESSION_CGROUPS", cgroups);
    }
    cmd
}

pub fn koa_cmd(cwd: &Path, script: &str) -> Command {
    let mut cmd = hermetic("timeout", cwd);
    cmd.args(["30", KOA, "-c", script]);
    cmd
}

pub fn koa(cwd: &Path, script: &str) -> Result<Run, Box<dyn Error>> {
    Ok(koa_cmd(cwd, script).output()?.into())
}

pub fn koa_with(cwd: &Path, script: &str, env: &[(&str, &OsStr)]) -> Result<Run, Box<dyn Error>> {
    Ok(koa_cmd(cwd, script)
        .envs(env.iter().copied())
        .output()?
        .into())
}

pub fn koa_args(
    cwd: &Path,
    args: &[&str],
    stdin: &str,
    env: &[(&str, &OsStr)],
) -> Result<Run, Box<dyn Error>> {
    let mut child = hermetic("timeout", cwd)
        .args(["20", KOA])
        .args(args)
        .envs(env.iter().copied())
        .stdin(Stdio::piped())
        .spawn()?;
    child
        .stdin
        .take()
        .ok_or("stdin")?
        .write_all(stdin.as_bytes())?;
    Ok(child.wait_with_output()?.into())
}

pub fn spawn_rpc(cwd: &Path, env: &[(&str, &OsStr)]) -> Result<KillOnDrop, Box<dyn Error>> {
    Ok(KillOnDrop(
        hermetic(KOA, cwd)
            .arg("--rpc")
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?,
    ))
}

pub fn spawn_server(cwd: &Path, sock: &Path) -> Result<KillOnDrop, Box<dyn Error>> {
    spawn_server_with_env(cwd, sock, &[])
}

pub fn spawn_server_with_env(
    cwd: &Path,
    sock: &Path,
    env: &[(&str, &OsStr)],
) -> Result<KillOnDrop, Box<dyn Error>> {
    Ok(KillOnDrop(
        hermetic(KOA, cwd)
            .arg("--socket")
            .arg(sock)
            .envs(env.iter().copied())
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .spawn()?,
    ))
}

pub fn server_run(cwd: &Path, sock: &Path) -> Result<Run, Box<dyn Error>> {
    Ok(hermetic("timeout", cwd)
        .args(["3", KOA, "--socket"])
        .arg(sock)
        .output()?
        .into())
}

enum RpcWriter {
    Child(KillOnDrop),
    Socket(UnixStream),
}

enum RpcReader {
    Channel(mpsc::Receiver<String>),
    Stream(BufReader<UnixStream>),
}

impl RpcReader {
    fn recv_line(&mut self, wait: Duration) -> Option<String> {
        match self {
            Self::Channel(rx) => rx.recv_timeout(wait).ok(),
            Self::Stream(reader) => {
                if reader.get_ref().set_read_timeout(Some(wait)).is_err() {
                    return None;
                }
                let mut line = String::new();
                match reader.read_line(&mut line) {
                    Ok(0) | Err(_) => None,
                    Ok(_) => Some(line.trim_end_matches(['\r', '\n']).to_string()),
                }
            }
        }
    }
}

pub fn wait_socket(sock: &Path, reply: Duration) -> Result<UnixStream, Box<dyn Error>> {
    let start = Instant::now();
    loop {
        match UnixStream::connect(sock) {
            Ok(stream) => {
                stream.set_read_timeout(Some(reply))?;
                return Ok(stream);
            }
            Err(e) if start.elapsed() >= Duration::from_secs(5) => {
                return Err(format!("socket never came up: {e}").into());
            }
            Err(_) => std::thread::sleep(Duration::from_millis(20)),
        }
    }
}

pub struct RpcClient {
    writer: RpcWriter,
    reader: RpcReader,
    next_id: u64,
    reply_timeout: Duration,
}

impl RpcClient {
    pub fn start(cwd: &Path) -> Result<Self, Box<dyn Error>> {
        Self::start_with_env(cwd, &[])
    }

    pub fn start_with_env(cwd: &Path, env: &[(&str, &OsStr)]) -> Result<Self, Box<dyn Error>> {
        let mut child = spawn_rpc(cwd, env)?;
        let stdout = child.0.stdout.take().ok_or("rpc stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            writer: RpcWriter::Child(child),
            reader: RpcReader::Channel(lines),
            next_id: 1,
            reply_timeout: REPLY_TIMEOUT,
        })
    }

    pub fn connect(stream: UnixStream) -> Result<Self, Box<dyn Error>> {
        let reader = BufReader::new(stream.try_clone()?);
        Ok(Self {
            writer: RpcWriter::Socket(stream),
            reader: RpcReader::Stream(reader),
            next_id: 1,
            reply_timeout: REPLY_TIMEOUT,
        })
    }

    pub fn connect_to(sock: &Path, reply: Duration) -> Result<Self, Box<dyn Error>> {
        let mut client = Self::connect(wait_socket(sock, reply)?)?;
        client.reply_timeout = reply;
        Ok(client)
    }

    pub fn session(cwd: &Path) -> Result<(Self, String), Box<dyn Error>> {
        Self::session_with_env(cwd, &[])
    }

    pub fn session_with_env(
        cwd: &Path,
        env: &[(&str, &OsStr)],
    ) -> Result<(Self, String), Box<dyn Error>> {
        let mut rpc = Self::start_with_env(cwd, env)?;
        let id = rpc.create_session()?;
        Ok((rpc, id))
    }

    pub fn create_session(&mut self) -> Result<String, Box<dyn Error>> {
        let created = self.request("session.create", json!({}))?;
        created
            .last()
            .and_then(|v| v["result"]["session_id"].as_str())
            .map(str::to_string)
            .ok_or_else(|| format!("session.create reply: {created:?}").into())
    }

    pub fn pid(&self) -> u32 {
        match &self.writer {
            RpcWriter::Child(child) => child.0.id(),
            RpcWriter::Socket(_) => 0,
        }
    }

    pub fn close_stdin(&mut self) {
        if let RpcWriter::Child(child) = &mut self.writer {
            child.0.stdin.take();
        }
    }

    pub fn exit_status(&mut self, patience: Duration) -> Result<i32, Box<dyn Error>> {
        let RpcWriter::Child(child) = &mut self.writer else {
            return Err("socket client has no child process".into());
        };
        let end = Instant::now() + patience;
        loop {
            if let Some(status) = child.0.try_wait()? {
                return Ok(match status.code() {
                    Some(code) => code,
                    None => 128 + status.signal().unwrap_or(0),
                });
            }
            assert!(Instant::now() < end, "the monitor never exited");
            std::thread::sleep(Duration::from_millis(25));
        }
    }

    pub fn patient(&mut self) {
        self.reply_timeout = HEAVY_REPLY_TIMEOUT;
    }

    pub fn send(&mut self, request: &Value) -> Result<(), Box<dyn Error>> {
        self.send_raw_bytes(format!("{request}\n").as_bytes())
    }

    pub fn send_raw(&mut self, text: &str) -> Result<(), Box<dyn Error>> {
        self.send_raw_bytes(text.as_bytes())
    }

    pub fn send_raw_bytes(&mut self, bytes: &[u8]) -> Result<(), Box<dyn Error>> {
        match &mut self.writer {
            RpcWriter::Child(child) => {
                let stdin = child.0.stdin.as_mut().ok_or("rpc stdin")?;
                stdin.write_all(bytes)?;
                stdin.flush()?;
            }
            RpcWriter::Socket(stream) => {
                stream.write_all(bytes)?;
                stream.flush()?;
            }
        }
        Ok(())
    }

    pub fn read_line(&mut self) -> Option<String> {
        self.reader.recv_line(self.reply_timeout)
    }

    pub fn until_done(&mut self, id: u64) -> Result<Vec<Value>, Box<dyn Error>> {
        let end = Instant::now() + self.reply_timeout;
        let mut out = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(line) = self.reader.recv_line(left) else {
                break;
            };
            let event: Value = serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
            let done = is_final(&event, id);
            out.push(event);
            if done {
                break;
            }
        }
        Ok(out)
    }

    pub fn until_mentions(&mut self, needle: &str) -> Result<(), Box<dyn Error>> {
        let end = Instant::now() + self.reply_timeout;
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Some(line) = self.reader.recv_line(left) else {
                return Err("connection closed".into());
            };
            if line.contains(needle) {
                return Ok(());
            }
        }
        Err(format!("timed out waiting for {needle:?}").into())
    }

    pub fn call(&mut self, id: u64, request: Value) -> Result<Vec<Value>, Box<dyn Error>> {
        self.send(&request)?;
        self.until_done(id)
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Vec<Value>, Box<dyn Error>> {
        let id = self.next_id;
        self.next_id += 1;
        self.send(&json!({"id": id, "method": method, "params": params}))?;
        self.until_done(id)
    }

    pub fn collect(&mut self, quiet: Duration) -> Vec<String> {
        let end = Instant::now() + self.reply_timeout;
        let mut lines = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            match self.reader.recv_line(left.min(quiet)) {
                Some(line) => lines.push(line),
                None => break,
            }
        }
        lines
    }

    pub fn pipeline(&mut self, calls: &[(&str, Value)]) -> Result<Vec<Vec<Value>>, Box<dyn Error>> {
        let first = self.next_id;
        let mut wire = String::new();
        for (method, params) in calls {
            let id = self.next_id;
            self.next_id += 1;
            wire.push_str(&json!({"id": id, "method": method, "params": params}).to_string());
            wire.push('\n');
        }
        self.send_raw(&wire)?;
        let mut replies = vec![Vec::new(); calls.len()];
        let mut open = calls.len();
        let end = Instant::now() + self.reply_timeout;
        while open > 0 {
            let left = end
                .checked_duration_since(Instant::now())
                .ok_or("pipeline timed out")?;
            let line = self.reader.recv_line(left).ok_or("pipeline timed out")?;
            let event: Value = serde_json::from_str(&line).map_err(|e| format!("{e}: {line}"))?;
            let slot = event["id"]
                .as_u64()
                .and_then(|id| id.checked_sub(first))
                .and_then(|n| usize::try_from(n).ok())
                .filter(|n| *n < calls.len())
                .ok_or_else(|| format!("reply for no request: {line}"))?;
            let done = is_final(&event, first + slot as u64);
            replies[slot].push(event);
            open -= usize::from(done);
        }
        Ok(replies)
    }

    pub fn exec(
        &mut self,
        sid: &str,
        command: &str,
        timeout_ms: Option<u64>,
    ) -> Result<Vec<Value>, Box<dyn Error>> {
        self.request(
            "exec",
            json!({"session_id": sid, "command": command, "timeout_ms": timeout_ms}),
        )
    }
}

pub fn is_final(event: &Value, id: u64) -> bool {
    event["id"] == id
        && (event["event"] == "completed"
            || event.get("error").is_some()
            || event.get("result").is_some())
}

pub fn stream(events: &[Value], key: &str) -> String {
    events.iter().filter_map(|e| e[key].as_str()).collect()
}

pub fn completed(events: &[Value]) -> Result<&Value, Box<dyn Error>> {
    Ok(events
        .iter()
        .find(|e| e["event"] == "completed")
        .ok_or_else(|| format!("no completed event: {events:?}"))?)
}

pub fn rerun_with_env(test: &str, env: &[(&str, &str)]) -> Result<Run, Box<dyn Error>> {
    let mut cmd = Command::new(std::env::current_exe()?);
    cmd.args(["--exact", test, "--nocapture"])
        .envs(env.iter().copied())
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    Ok(cmd.output()?.into())
}

pub fn error_code(events: &[Value]) -> Option<&str> {
    events.last()?["error"]["code"].as_str()
}

pub fn children_of(parent: u32) -> Result<Vec<u32>, Box<dyn Error>> {
    let mut found = Vec::new();
    for entry in std::fs::read_dir("/proc")? {
        let entry = entry?;
        let Some(pid) = entry
            .file_name()
            .to_str()
            .and_then(|n| n.parse::<u32>().ok())
        else {
            continue;
        };
        let Ok(stat) = std::fs::read_to_string(entry.path().join("stat")) else {
            continue;
        };
        let ppid = stat
            .rsplit(')')
            .next()
            .and_then(|rest| rest.split_whitespace().nth(1))
            .and_then(|ppid| ppid.parse::<u32>().ok());
        if ppid == Some(parent) {
            found.push(pid);
        }
    }
    Ok(found)
}

pub fn newest_supervisor_of(server: u32) -> Result<u32, Box<dyn Error>> {
    children_of(server)?
        .into_iter()
        .max()
        .ok_or_else(|| "the server has no worker".into())
}

pub fn newest_worker_of(server: u32) -> Result<u32, Box<dyn Error>> {
    let supervisor = newest_supervisor_of(server)?;
    children_of(supervisor)?
        .into_iter()
        .max()
        .ok_or_else(|| "the newest supervisor has no worker yet".into())
}

pub fn kill(pid: u32) {
    let _ = Command::new("kill").args(["-9", &pid.to_string()]).status();
}

pub fn signal(pid: u32, name: &str) {
    let _ = Command::new("kill")
        .args(["-s", name, &pid.to_string()])
        .status();
}
