use std::fs::OpenOptions;
use std::io::{self, BufRead, BufReader, Write};
use std::os::unix::net::UnixStream;
use std::process::ExitCode;

fn env_bool_false(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "0" | "false" | "no" | "off"
        )
    })
}

fn env_bool_true(key: &str) -> bool {
    std::env::var(key).is_ok_and(|v| {
        matches!(
            v.trim().to_ascii_lowercase().as_str(),
            "1" | "true" | "yes" | "on"
        )
    })
}

fn build_request(script: &str) -> serde_json::Value {
    let session_id = std::env::var("KOA_SESSION")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "default".to_string());
    let format = std::env::var("KOA_FORMAT")
        .ok()
        .filter(|s| !s.is_empty())
        .unwrap_or_else(|| "text".to_string());
    let initial_cwd = std::env::current_dir()
        .ok()
        .map(|p| p.to_string_lossy().into_owned());
    let writable_paths: Vec<String> = std::env::var("KOA_WRITABLE_PATHS")
        .ok()
        .map(|raw| {
            raw.split(':')
                .filter(|s| !s.is_empty())
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let allow_network = !env_bool_false("KOA_ALLOW_NETWORK");
    let dry_run = env_bool_true("KOA_DRY_RUN");
    let max_output_bytes = std::env::var("KOA_MAX_OUTPUT_BYTES")
        .ok()
        .and_then(|v| v.parse::<usize>().ok());
    let timeout_ms = std::env::var("KOA_TIMEOUT_MS")
        .ok()
        .and_then(|v| v.parse::<u64>().ok());

    let mut params = serde_json::json!({
        "session_id": session_id,
        "command": script,
        "auto_create": true,
        "format": format,
        "policy": {
            "writable_paths": writable_paths,
            "allow_network": allow_network,
            "dry_run": dry_run,
        }
    });
    if let Some(obj) = params.as_object_mut() {
        if let Some(cwd) = initial_cwd {
            obj.insert("initial_cwd".to_string(), serde_json::Value::String(cwd));
        }
        if let Some(max_b) = max_output_bytes {
            obj.insert(
                "max_output_bytes".to_string(),
                serde_json::Value::Number(max_b.into()),
            );
        }
        if let Some(ms) = timeout_ms {
            obj.insert(
                "timeout_ms".to_string(),
                serde_json::Value::Number(ms.into()),
            );
        }
    }
    serde_json::json!({
        "id": 1,
        "method": "exec",
        "params": params,
    })
}

fn append_meta_log(script: &str, msg: &serde_json::Value) {
    let Ok(log_path) = std::env::var("KOA_META_LOG") else {
        return;
    };
    if log_path.is_empty() {
        return;
    }
    let entry = serde_json::json!({
        "command": script,
        "exit_code": msg.get("exit_code"),
        "duration_ms": msg.get("duration_ms"),
        "read_files_manifest": msg.get("read_files_manifest"),
        "mutated_files_manifest": msg.get("mutated_files_manifest"),
        "landlock_status": msg.get("landlock_status"),
        "truncated": msg.get("truncated"),
        "spill_uri": msg.get("spill_uri"),
    });
    if let Ok(mut file) = OpenOptions::new().create(true).append(true).open(log_path) {
        let _ = writeln!(file, "{entry}");
    }
}

pub(crate) fn try_attach_socket(script: &str) -> Option<ExitCode> {
    let sock_path = std::env::var_os("KOA_SOCK")?;
    if sock_path.is_empty() {
        return None;
    }
    let mut stream = UnixStream::connect(&sock_path).ok()?;
    let req = build_request(script);
    let mut payload = serde_json::to_string(&req).ok()?;
    payload.push('\n');
    stream.write_all(payload.as_bytes()).ok()?;
    stream.flush().ok()?;

    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    let mut emitted_any = false;
    let mut out = io::stdout().lock();
    let mut err = io::stderr().lock();

    loop {
        line.clear();
        match reader.read_line(&mut line) {
            Ok(0) => {
                return emitted_any.then_some(ExitCode::from(1));
            }
            Ok(_) => {}
            Err(_) => {
                return emitted_any.then_some(ExitCode::from(1));
            }
        }
        let trimmed = line.trim();
        if trimmed.is_empty() {
            continue;
        }
        let Ok(msg) = serde_json::from_str::<serde_json::Value>(trimmed) else {
            continue;
        };
        if let Some(rpc_err) = msg.get("error").filter(|v| !v.is_null()) {
            let code = rpc_err
                .get("code")
                .and_then(|v| v.as_str())
                .unwrap_or("E_RPC");
            let message = rpc_err
                .get("message")
                .and_then(|v| v.as_str())
                .unwrap_or("rpc error");
            if code == "E_SESSION_BUSY" && !emitted_any {
                return None;
            }
            if code.starts_with("E_EXPECTED_")
                || code.starts_with("E_UNTERMINATED_")
                || code.starts_with("E_UNCLOSED_")
                || code == "E_SYNTAX"
            {
                let _ = writeln!(err, "koa: syntax error ({code}): {message}");
                let _ = err.flush();
                return Some(ExitCode::from(2));
            }
            let _ = writeln!(err, "koa: {code}: {message}");
            let _ = err.flush();
            return Some(ExitCode::from(1));
        }
        match msg.get("event").and_then(|v| v.as_str()) {
            Some("stream_chunk") => {
                if let Some(s) = msg.get("stdout").and_then(|v| v.as_str()) {
                    let _ = out.write_all(s.as_bytes());
                    emitted_any = true;
                }
                if let Some(s) = msg.get("compact").and_then(|v| v.as_str()) {
                    let _ = out.write_all(s.as_bytes());
                    emitted_any = true;
                }
                if let Some(records) = msg.get("records").and_then(|v| v.as_array()) {
                    for rec in records {
                        let _ = writeln!(out, "{rec}");
                    }
                    emitted_any = true;
                }
                if let Some(s) = msg.get("stderr").and_then(|v| v.as_str()) {
                    let _ = err.write_all(s.as_bytes());
                    emitted_any = true;
                }
            }
            Some("policy_blocked") => {
                let reason = msg
                    .get("reason")
                    .and_then(|v| v.as_str())
                    .unwrap_or("blocked by policy");
                let _ = writeln!(err, "koa: policy blocked: {reason}");
                emitted_any = true;
            }
            Some("rule_triggered") => {
                let rule = msg.get("rule").and_then(|v| v.as_str()).unwrap_or("rule");
                let matched = msg
                    .get("matched_line")
                    .and_then(|v| v.as_str())
                    .unwrap_or("");
                let _ = writeln!(err, "koa: rule triggered ({rule}): {matched}");
                emitted_any = true;
            }
            Some("completed") => {
                append_meta_log(script, &msg);
                let _ = out.flush();
                let _ = err.flush();
                let code = msg.get("exit_code").and_then(|v| v.as_i64()).unwrap_or(0) as i32;
                return Some(ExitCode::from((code & 0xff) as u8));
            }
            _ => {}
        }
    }
}
