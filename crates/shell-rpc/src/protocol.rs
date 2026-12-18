use serde::{Deserialize, Serialize};
use shell_kernel::{LandlockStatus, SandboxPolicy};
use shell_value::{Code, Records, Status, StructuredDiagnostic};

pub(crate) fn diag(code: Code, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, message, None, None)
}

pub(crate) fn not_found(id: &str) -> StructuredDiagnostic {
    diag(Code::SessionNotFound, format!("session `{id}` not found"))
}

pub(crate) fn io_err(code: Code) -> impl FnOnce(std::io::Error) -> StructuredDiagnostic {
    move |e| StructuredDiagnostic::from_io(code, &e, None)
}

pub(crate) fn parse_params<T: serde::de::DeserializeOwned>(
    params: serde_json::Value,
) -> Result<T, StructuredDiagnostic> {
    let params = if params.is_null() {
        serde_json::json!({})
    } else {
        params
    };
    serde_json::from_value(params).map_err(|e| diag(Code::RpcParams, e.to_string()))
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RpcRequest {
    pub id: Option<serde_json::Value>,
    pub method: String,
    #[serde(default)]
    pub params: serde_json::Value,
}

fn default_true() -> bool {
    true
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StreamRule {
    pub name: String,
    pub pattern: String,
    #[serde(default = "default_true")]
    pub abort_on_match: bool,
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum OutputFormat {
    #[default]
    Json,
    Compact,
    Text,
}

impl<'de> Deserialize<'de> for OutputFormat {
    fn deserialize<D: serde::Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        Ok(
            match Option::<String>::deserialize(deserializer)?.as_deref() {
                Some("compact") => Self::Compact,
                Some("text") => Self::Text,
                _ => Self::Json,
            },
        )
    }
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecParams {
    pub session_id: String,
    pub command: String,
    #[serde(default)]
    pub max_output_bytes: Option<usize>,
    #[serde(default)]
    pub timeout_ms: Option<u64>,
    #[serde(default)]
    pub policy: Option<SandboxPolicy>,
    #[serde(default)]
    pub stream_rules: Vec<StreamRule>,
    #[serde(default)]
    pub format: OutputFormat,
    #[serde(default)]
    pub auto_create: bool,
    #[serde(default)]
    pub initial_cwd: Option<String>,
}

#[derive(Debug, Clone, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct CreateParams {
    #[serde(default)]
    pub policy: Option<SandboxPolicy>,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SessionIdParams {
    pub session_id: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkParams {
    pub session_id: String,
    #[serde(default)]
    pub isolated: bool,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreParams {
    pub snapshot: String,
    #[serde(default)]
    pub policy: Option<SandboxPolicy>,
}

#[derive(Debug, Clone, Serialize)]
#[serde(untagged)]
pub enum RpcResponse<'a> {
    Ok {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        result: serde_json::Value,
    },
    Err {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        error: StructuredDiagnostic,
    },
}

#[derive(Debug, Clone, Serialize)]
#[serde(tag = "event", rename_all = "snake_case")]
pub enum RpcEvent<'a> {
    ProcessSpawned {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        pid: u32,
        argv: Vec<String>,
        cwd: String,
    },
    StreamChunk {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        #[serde(skip_serializing_if = "Option::is_none")]
        records: Option<Records<'a>>,
        #[serde(skip_serializing_if = "Option::is_none")]
        compact: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        stdout: Option<String>,
        #[serde(skip_serializing_if = "Option::is_none")]
        stderr: Option<String>,
    },
    PolicyBlocked {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        reason: String,
        command: String,
    },
    RuleTriggered {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        rule: String,
        matched_line: String,
    },
    Completed {
        #[serde(skip_serializing_if = "Option::is_none")]
        id: Option<&'a serde_json::Value>,
        exit_code: Status,
        duration_ms: u64,
        mutated_files_manifest: Vec<String>,
        #[serde(skip_serializing_if = "Vec::is_empty")]
        read_files_manifest: Vec<String>,
        landlock_status: LandlockStatus,
        truncated: bool,
        #[serde(skip_serializing_if = "Option::is_none")]
        spill_uri: Option<String>,
    },
}

#[derive(Deserialize)]
struct Addressed {
    id: Option<serde_json::Value>,
}

const EVENT_PREFIX: &[u8] = b"{\"event\":\"";

pub(crate) fn answers(line: &[u8]) -> Option<Option<serde_json::Value>> {
    let ends = match line.strip_prefix(EVENT_PREFIX) {
        Some(event) => event.starts_with(b"completed\""),
        None => true,
    };
    ends.then(|| {
        serde_json::from_slice::<Addressed>(line)
            .ok()
            .and_then(|addressed| addressed.id)
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(event: &RpcEvent) -> Vec<u8> {
        serde_json::to_vec(event).unwrap()
    }

    #[test]
    fn only_a_response_or_a_completed_event_answers_a_request() {
        let id = serde_json::json!(7);
        let completed = line(&RpcEvent::Completed {
            id: Some(&id),
            exit_code: Status::OK,
            duration_ms: 1,
            mutated_files_manifest: Vec::new(),
            read_files_manifest: Vec::new(),
            landlock_status: LandlockStatus::default(),
            truncated: false,
            spill_uri: None,
        });
        assert_eq!(answers(&completed), Some(Some(id.clone())));
        let chunk = line(&RpcEvent::StreamChunk {
            id: Some(&id),
            records: None,
            compact: None,
            stdout: Some("completed".into()),
            stderr: None,
        });
        let spawned = line(&RpcEvent::ProcessSpawned {
            id: Some(&id),
            pid: 1,
            argv: Vec::new(),
            cwd: String::new(),
        });
        let blocked = line(&RpcEvent::PolicyBlocked {
            id: Some(&id),
            reason: "no".into(),
            command: "x".into(),
        });
        let matched = line(&RpcEvent::RuleTriggered {
            id: Some(&id),
            rule: "r".into(),
            matched_line: "m".into(),
        });
        for event in [chunk, spawned, blocked, matched] {
            assert_eq!(answers(&event), None, "{}", String::from_utf8_lossy(&event));
        }
        let ok = serde_json::to_vec(&RpcResponse::Ok {
            id: Some(&id),
            result: serde_json::json!({}),
        })
        .unwrap();
        let failed = serde_json::to_vec(&RpcResponse::Err {
            id: None,
            error: diag(Code::RpcParse, "bad"),
        })
        .unwrap();
        assert_eq!(answers(&ok), Some(Some(id)));
        assert_eq!(answers(&failed), Some(None));
    }
}
