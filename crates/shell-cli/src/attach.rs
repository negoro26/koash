use std::fs::OpenOptions;
use std::io::{BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

use serde_json::{Value, json};

fn env_text(key: &str) -> Option<String> {
    std::env::var(key).ok().filter(|value| !value.is_empty())
}

fn env_flag(key: &str, default: bool) -> bool {
    match env_text(key)
        .map(|v| v.trim().to_ascii_lowercase())
        .as_deref()
    {
        Some("0" | "false" | "no" | "off") => false,
        Some("1" | "true" | "yes" | "on") => true,
        _ => default,
    }
}

fn request(script: &str) -> Value {
    let writable = env_text("KOA_WRITABLE_PATHS").unwrap_or_default();
    let writable_paths: Vec<&str> = writable
        .split(':')
        .filter(|path| !path.is_empty())
        .collect();
    let mut params = json!({
        "session_id": env_text("KOA_SESSION").unwrap_or_else(|| "default".to_string()),
        "command": script,
        "auto_create": true,
        "format": env_text("KOA_FORMAT").unwrap_or_else(|| "text".to_string()),
        "policy": {
            "writable_paths": writable_paths,
            "allow_network": env_flag("KOA_ALLOW_NETWORK", true),
            "dry_run": env_flag("KOA_DRY_RUN", false),
        },
    });
    let optional = [
        (
            "initial_cwd",
            std::env::current_dir()
                .ok()
                .map(|dir| json!(dir.to_string_lossy())),
        ),
        (
            "max_output_bytes",
            env_text("KOA_MAX_OUTPUT_BYTES")
                .and_then(|v| v.parse::<u64>().ok())
                .map(Value::from),
        ),
        (
            "timeout_ms",
            env_text("KOA_TIMEOUT_MS")
                .and_then(|v| v.parse::<u64>().ok())
                .map(Value::from),
        ),
    ];
    for (key, value) in optional {
        if let (Some(value), Some(map)) = (value, params.as_object_mut()) {
            map.insert(key.to_string(), value);
        }
    }
    json!({ "id": 1, "method": "exec", "params": params })
}

fn log_completion(script: &str, completed: &Value) {
    let Some(path) = env_text("KOA_META_LOG") else {
        return;
    };
    let mut entry = completed.clone();
    if let Some(map) = entry.as_object_mut() {
        map.remove("event");
        map.remove("id");
        map.insert("command".to_string(), json!(script));
    }
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(path) {
        let _ = writeln!(file, "{entry}");
    }
}

fn text<'a>(message: &'a Value, key: &str) -> Option<&'a str> {
    message.get(key).and_then(Value::as_str)
}

pub(crate) fn try_attach_socket(script: &str) -> Option<ExitCode> {
    if shell_syntax::parse(script).is_err() {
        return None;
    }
    let mut stream =
        UnixStream::connect(std::env::var_os("KOA_SOCK").filter(|s| !s.is_empty())?).ok()?;
    writeln!(stream, "{}", request(script)).ok()?;
    let mut out = std::io::stdout().lock();
    let mut err = std::io::stderr().lock();
    let mut emitted = false;
    for line in BufReader::new(stream).lines() {
        let Ok(message) = serde_json::from_str::<Value>(line.ok()?.trim()) else {
            continue;
        };
        if let Some(error) = message.get("error").filter(|error| !error.is_null()) {
            let code = text(error, "code").unwrap_or("E_RPC");
            if code == "E_SESSION_BUSY" && !emitted {
                return None;
            }
            let _ = writeln!(err, "koa: {code}: {}", text(error, "message").unwrap_or(""));
            return Some(ExitCode::FAILURE);
        }
        match text(&message, "event") {
            Some("stream_chunk") => {
                emitted = true;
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
                emitted = true;
                let _ = writeln!(
                    err,
                    "koa: policy blocked: {}",
                    text(&message, "reason").unwrap_or("blocked by policy")
                );
            }
            Some("rule_triggered") => {
                emitted = true;
                let _ = writeln!(
                    err,
                    "koa: rule triggered ({}): {}",
                    text(&message, "rule").unwrap_or("rule"),
                    text(&message, "matched_line").unwrap_or("")
                );
            }
            Some("completed") => {
                log_completion(script, &message);
                let _ = out.flush();
                let code = message.get("exit_code").and_then(Value::as_i64);
                return Some(ExitCode::from(code.unwrap_or(0) as u8));
            }
            _ => {}
        }
    }
    emitted.then_some(ExitCode::FAILURE)
}
