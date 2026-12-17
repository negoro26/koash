use std::error::Error;
use std::ffi::OsStr;
use std::io::{BufRead, BufReader, Write};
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

pub fn piped(program: impl AsRef<OsStr>, cwd: &Path) -> Command {
    let mut cmd = Command::new(program);
    cmd.current_dir(cwd)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub fn koa_cmd(cwd: &Path, script: &str) -> Command {
    let mut cmd = Command::new("timeout");
    cmd.args(["30", KOA, "-c", script])
        .current_dir(cwd)
        .env("KOA", KOA)
        .env("HOME", cwd)
        .env("PWD", cwd)
        .env_remove("CDPATH")
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped());
    cmd
}

pub fn koa(cwd: &Path, script: &str) -> Result<Run, Box<dyn Error>> {
    Ok(koa_cmd(cwd, script).output()?.into())
}

pub struct RpcClient {
    child: KillOnDrop,
    lines: mpsc::Receiver<String>,
    next_id: u64,
}

impl RpcClient {
    pub fn start(cwd: &Path) -> Result<Self, Box<dyn Error>> {
        Self::start_with_env(cwd, &[])
    }

    pub fn start_with_env(cwd: &Path, env: &[(&str, &OsStr)]) -> Result<Self, Box<dyn Error>> {
        let mut child = Command::new(KOA)
            .arg("--rpc")
            .current_dir(cwd)
            .envs(env.iter().copied())
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()?;
        let stdout = child.stdout.take().ok_or("rpc stdout")?;
        let (tx, lines) = mpsc::channel();
        std::thread::spawn(move || {
            for line in BufReader::new(stdout).lines().map_while(Result::ok) {
                if tx.send(line).is_err() {
                    break;
                }
            }
        });
        Ok(Self {
            child: KillOnDrop(child),
            lines,
            next_id: 1,
        })
    }

    pub fn session(cwd: &Path) -> Result<(Self, String), Box<dyn Error>> {
        Self::session_with_env(cwd, &[])
    }

    pub fn session_with_env(
        cwd: &Path,
        env: &[(&str, &OsStr)],
    ) -> Result<(Self, String), Box<dyn Error>> {
        let mut rpc = Self::start_with_env(cwd, env)?;
        let created = rpc.request("session.create", json!({}))?;
        let id = created
            .last()
            .and_then(|v| v["result"]["session_id"].as_str())
            .ok_or("session.create reply")?
            .to_string();
        Ok((rpc, id))
    }

    pub fn request(&mut self, method: &str, params: Value) -> Result<Vec<Value>, Box<dyn Error>> {
        let id = self.next_id;
        self.next_id += 1;
        let stdin = self.child.0.stdin.as_mut().ok_or("rpc stdin")?;
        writeln!(
            stdin,
            "{}",
            json!({"id": id, "method": method, "params": params})
        )?;
        stdin.flush()?;
        let end = Instant::now() + Duration::from_secs(10);
        let mut out = Vec::new();
        while let Some(left) = end.checked_duration_since(Instant::now()) {
            let Ok(line) = self.lines.recv_timeout(left) else {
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
