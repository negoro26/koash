use std::ffi::OsString;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::path::Path;
use std::process::ExitCode;

use serde_json::{Value, json};

fn env_text(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

fn policy_text(key: &str) -> Result<Option<String>, String> {
    match std::env::var(key) {
        Ok(value) if value.is_empty() => Err(format!(
            "{key} is set but empty; unset it or give it a value"
        )),
        Ok(value) => Ok(Some(value)),
        Err(std::env::VarError::NotPresent) => Ok(None),
        Err(std::env::VarError::NotUnicode(_)) => Err(format!("{key} is not valid UTF-8")),
    }
}

fn env_flag(key: &str) -> Result<Option<bool>, String> {
    match policy_text(key)?
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        None => Ok(None),
        Some("0" | "false" | "no" | "off") => Ok(Some(false)),
        Some("1" | "true" | "yes" | "on") => Ok(Some(true)),
        Some(other) => Err(format!(
            "{key}={other} is not a boolean (use 1/true/yes/on or 0/false/no/off)"
        )),
    }
}

fn env_number(key: &str) -> Result<Option<u64>, String> {
    policy_text(key)?
        .map(|v| {
            v.parse::<u64>()
                .map_err(|_| format!("{key}={v} is not a non-negative integer"))
        })
        .transpose()
}

fn writable_paths() -> Result<Vec<String>, String> {
    let Some(raw) = policy_text("KOA_WRITABLE_PATHS")? else {
        return Ok(Vec::new());
    };
    let paths: Vec<String> = raw
        .split(':')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect();
    if paths.is_empty() {
        return Err(format!("KOA_WRITABLE_PATHS={raw} names no directory"));
    }
    Ok(paths)
}

const POLICY_VARIABLES: [&str; 5] = [
    "KOA_WRITABLE_PATHS",
    "KOA_ALLOW_NETWORK",
    "KOA_DRY_RUN",
    "KOA_TIMEOUT_MS",
    "KOA_MAX_OUTPUT_BYTES",
];

fn policy_variable_set() -> Option<&'static str> {
    POLICY_VARIABLES
        .into_iter()
        .find(|key| std::env::var_os(key).is_some())
}

pub(crate) fn refuse_unattachable() -> Option<ExitCode> {
    let key = policy_variable_set()?;
    eprintln!(
        "koa: {key} is set but this invocation cannot attach to a server; refusing to run it without the policy"
    );
    Some(ExitCode::from(2))
}

struct Settings {
    writable_paths: Vec<String>,
    allow_network: bool,
    dry_run: bool,
    timeout_ms: Option<u64>,
    max_output_bytes: Option<u64>,
    constrained: bool,
}

impl Settings {
    fn from_env() -> Result<Self, String> {
        Ok(Self {
            writable_paths: writable_paths()?,
            allow_network: env_flag("KOA_ALLOW_NETWORK")?.unwrap_or(true),
            dry_run: env_flag("KOA_DRY_RUN")?.unwrap_or(false),
            timeout_ms: env_number("KOA_TIMEOUT_MS")?,
            max_output_bytes: env_number("KOA_MAX_OUTPUT_BYTES")?,
            constrained: policy_variable_set().is_some(),
        })
    }

    fn request(&self, script: &str) -> Value {
        let mut params = json!({
            "session_id": env_text("KOA_SESSION").unwrap_or_else(|| "default".to_string()),
            "command": script,
            "auto_create": true,
            "format": env_text("KOA_FORMAT").unwrap_or_else(|| "text".to_string()),
            "policy": {
                "writable_paths": self.writable_paths,
                "allow_network": self.allow_network,
                "dry_run": self.dry_run,
            },
        });
        let optional = [
            (
                "initial_cwd",
                std::env::current_dir()
                    .ok()
                    .map(|dir| json!(dir.to_string_lossy())),
            ),
            ("max_output_bytes", self.max_output_bytes.map(Value::from)),
            ("timeout_ms", self.timeout_ms.map(Value::from)),
        ];
        for (key, value) in optional {
            if let (Some(value), Some(map)) = (value, params.as_object_mut()) {
                map.insert(key.to_string(), value);
            }
        }
        json!({ "id": 1, "method": "exec", "params": params })
    }
}

fn log_completion(path: &str, script: &str, completed: &Value) {
    let mut entry = completed.clone();
    if let Some(map) = entry.as_object_mut() {
        map.remove("event");
        map.remove("id");
        map.insert("command".to_string(), json!(script));
    }
    if let Ok(mut file) = shell_kernel::open_private_append(Path::new(path)) {
        let _ = writeln!(file, "{entry}");
    }
}

fn text<'a>(message: &'a Value, key: &str) -> Option<&'a str> {
    message.get(key).and_then(Value::as_str)
}

enum Failure {
    Unavailable(String),
    Broken(String),
}

fn attach(script: &str, settings: &Settings, sock: Option<OsString>) -> Result<ExitCode, Failure> {
    let sock = sock.ok_or_else(|| Failure::Unavailable("KOA_SOCK is not set".to_string()))?;
    let mut stream = UnixStream::connect(&sock).map_err(|e| {
        Failure::Unavailable(format!("cannot connect to {}: {e}", sock.to_string_lossy()))
    })?;
    shell_rpc::check_server(&stream)
        .map_err(|why| Failure::Unavailable(format!("{} {why}", sock.to_string_lossy())))?;
    writeln!(stream, "{}", settings.request(script))
        .map_err(|e| Failure::Unavailable(format!("cannot send the command: {e}")))?;
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let mut heard = false;
    for line in BufReader::new(stream).lines() {
        let line = line.map_err(|e| {
            if heard {
                Failure::Broken(format!("lost the server mid-command: {e}"))
            } else {
                Failure::Unavailable(format!("lost the server: {e}"))
            }
        })?;
        let Ok(message) = serde_json::from_str::<Value>(line.trim()) else {
            continue;
        };
        if let Some(error) = message.get("error").filter(|error| !error.is_null()) {
            let code = text(error, "code").unwrap_or("E_RPC");
            if code == "E_SESSION_BUSY" && !heard {
                return Err(Failure::Unavailable("the session is busy".to_string()));
            }
            let _ = writeln!(err, "koa: {code}: {}", text(error, "message").unwrap_or(""));
            return Ok(ExitCode::FAILURE);
        }
        heard = true;
        match text(&message, "event") {
            Some("stream_chunk") => {
                for key in ["stdout", "compact"] {
                    let _ = out.write_all(text(&message, key).unwrap_or("").as_bytes());
                }
                for record in message
                    .get("records")
                    .and_then(Value::as_array)
                    .into_iter()
                    .flatten()
                {
                    let _ = writeln!(out, "{record}");
                }
                let _ = err.write_all(text(&message, "stderr").unwrap_or("").as_bytes());
            }
            Some("policy_blocked") => {
                let _ = writeln!(
                    err,
                    "koa: policy blocked: {}",
                    text(&message, "reason").unwrap_or("blocked by policy")
                );
            }
            Some("rule_triggered") => {
                let _ = writeln!(
                    err,
                    "koa: rule triggered ({}): {}",
                    text(&message, "rule").unwrap_or("rule"),
                    text(&message, "matched_line").unwrap_or("")
                );
            }
            Some("completed") => {
                if let Some(path) = env_text("KOA_META_LOG") {
                    log_completion(&path, script, &message);
                }
                let _ = out.flush();
                let code = message
                    .get("exit_code")
                    .and_then(Value::as_i64)
                    .ok_or_else(|| {
                        Failure::Broken("the server's completed event has no exit_code".to_string())
                    })?;
                return Ok(ExitCode::from(code as u8));
            }
            _ => {}
        }
    }
    Err(if heard {
        Failure::Broken("the server closed the connection before the command completed".to_string())
    } else {
        Failure::Unavailable("the server closed the connection without replying".to_string())
    })
}

pub(crate) fn try_attach_socket(script: &str) -> Option<ExitCode> {
    let settings = match Settings::from_env() {
        Ok(settings) => settings,
        Err(message) => {
            eprintln!("koa: {message}");
            return Some(ExitCode::from(2));
        }
    };
    let sock = std::env::var_os("KOA_SOCK").filter(|s| !s.is_empty());
    if sock.is_none() && !settings.constrained {
        return None;
    }
    if shell_syntax::parse(script).is_err() {
        return None;
    }
    match attach(script, &settings, sock) {
        Ok(code) => Some(code),
        Err(Failure::Unavailable(_)) if !settings.constrained => None,
        Err(Failure::Unavailable(why)) => {
            eprintln!("koa: {why}; refusing to run without the policy set in the environment");
            Some(ExitCode::from(2))
        }
        Err(Failure::Broken(why)) => {
            eprintln!("koa: {why}");
            Some(ExitCode::FAILURE)
        }
    }
}

#[cfg(test)]
mod tests {
    #![expect(
        clippy::disallowed_methods,
        reason = "test fixtures are built in private temp dirs and helper programs are spawned directly"
    )]
    use super::*;
    use std::os::unix::fs::{MetadataExt, symlink};

    #[test]
    fn the_meta_log_is_private_and_never_written_through_a_link() {
        let dir = std::env::temp_dir().join(format!("koa-metalog-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let done = json!({"event": "completed", "id": 1, "exit_code": 0});

        let log = dir.join("log");
        log_completion(log.to_str().unwrap(), "echo hi", &done);
        assert_eq!(std::fs::metadata(&log).unwrap().mode() & 0o777, 0o600);
        assert!(std::fs::read_to_string(&log).unwrap().contains("echo hi"));

        let victim = dir.join("victim");
        std::fs::write(&victim, "precious\n").unwrap();
        let link = dir.join("link");
        symlink(&victim, &link).unwrap();
        log_completion(link.to_str().unwrap(), "echo leak", &done);
        assert_eq!(std::fs::read_to_string(&victim).unwrap(), "precious\n");
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
