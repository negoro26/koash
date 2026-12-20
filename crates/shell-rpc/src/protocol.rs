use serde::{Deserialize, Serialize};
use shell_core::value::{Code, Records, Status, StructuredDiagnostic};
use shell_core::{LandlockStatus, SandboxPolicy};

const MAX_MESSAGE: usize = 2048;

fn clip(mut message: String) -> String {
    if message.len() > MAX_MESSAGE {
        let mut end = MAX_MESSAGE;
        while !message.is_char_boundary(end) {
            end -= 1;
        }
        message.truncate(end);
        message.push('…');
    }
    message
}

pub(crate) fn diag(code: Code, message: impl Into<String>) -> StructuredDiagnostic {
    StructuredDiagnostic::new(code, clip(message.into()), None, None)
}

impl RpcResponse<'_> {
    pub(crate) fn failed(
        id: Option<&serde_json::Value>,
        mut error: StructuredDiagnostic,
    ) -> RpcResponse<'_> {
        error.message = clip(error.message);
        error.hint = error.hint.map(clip);
        RpcResponse::Err { id, error }
    }
}

pub(crate) fn answer_line(
    id: Option<&serde_json::Value>,
    result: Result<serde_json::Value, StructuredDiagnostic>,
) -> Vec<u8> {
    let response = match result {
        Ok(result) => RpcResponse::Ok { id, result },
        Err(error) => RpcResponse::failed(id, error),
    };
    let mut line = serde_json::to_vec(&response).unwrap_or_default();
    line.push(b'\n');
    line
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

const MAX_ID: usize = 4096;
pub(crate) const MAX_SESSION_ID: usize = 256;

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Envelope {
    id: Option<Box<serde_json::value::RawValue>>,
    pub method: String,
    params: Option<Box<serde_json::value::RawValue>>,
}

#[derive(Default, Deserialize)]
struct Routing {
    #[serde(default)]
    session_id: Option<String>,
    #[serde(default)]
    auto_create: bool,
}

pub(crate) struct Route {
    pub session_id: Option<String>,
    pub auto_create: bool,
}

fn parse_id(
    raw: Option<&serde_json::value::RawValue>,
) -> Result<Option<serde_json::Value>, StructuredDiagnostic> {
    let Some(raw) = raw else {
        return Ok(None);
    };
    if raw.get().len() > MAX_ID {
        return Err(diag(
            Code::RpcParse,
            format!("request id is longer than {MAX_ID} bytes"),
        ));
    }
    serde_json::from_str(raw.get()).map_err(|e| diag(Code::RpcParse, e.to_string()))
}

impl Envelope {
    pub(crate) fn id(&self) -> Result<Option<serde_json::Value>, StructuredDiagnostic> {
        parse_id(self.id.as_deref())
    }

    pub(crate) fn route(&self) -> Result<Route, StructuredDiagnostic> {
        let routing: Routing = self
            .params
            .as_ref()
            .and_then(|raw| serde_json::from_str(raw.get()).ok())
            .unwrap_or_default();
        if let Some(sid) = &routing.session_id
            && sid.len() > MAX_SESSION_ID
        {
            return Err(diag(
                Code::RpcParams,
                format!("session_id is longer than {MAX_SESSION_ID} bytes"),
            ));
        }
        Ok(Route {
            session_id: routing.session_id,
            auto_create: routing.auto_create,
        })
    }

    pub(crate) fn params<T: serde::de::DeserializeOwned>(&self) -> Result<T, StructuredDiagnostic> {
        let value = match &self.params {
            Some(raw) => {
                serde_json::from_str(raw.get()).map_err(|e| diag(Code::RpcParams, e.to_string()))?
            }
            None => serde_json::Value::Null,
        };
        parse_params(value)
    }
}

pub(crate) fn salvage_id(line: &str) -> Option<serde_json::Value> {
    #[derive(Deserialize)]
    struct Addressed {
        id: Option<Box<serde_json::value::RawValue>>,
    }
    parse_id(serde_json::from_str::<Addressed>(line).ok()?.id.as_deref())
        .ok()
        .flatten()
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

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(transparent)]
pub struct CeilingText(pub String);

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
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub idle_secs: Option<u64>,
}

#[derive(Debug, Clone, Copy, Default, Deserialize)]
pub(crate) struct LimitRequest {
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub idle_secs: Option<u64>,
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
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub idle_secs: Option<u64>,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ForkOrder {
    pub session_id: String,
    pub isolated: bool,
    pub token: String,
}

#[derive(Debug, Clone, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RestoreParams {
    pub snapshot: String,
    #[serde(default)]
    pub policy: Option<SandboxPolicy>,
    #[serde(default)]
    pub memory_mb: Option<u64>,
    #[serde(default)]
    pub idle_secs: Option<u64>,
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

const EVENT_PREFIX: &[u8] = b"{\"event\":\"";
const EVENTS: [&[u8]; 5] = [
    b"completed",
    b"stream_chunk",
    b"process_spawned",
    b"policy_blocked",
    b"rule_triggered",
];

fn leading_id(rest: &[u8]) -> Option<Option<serde_json::Value>> {
    let value = rest.strip_prefix(b"\"id\":")?;
    let id = serde_json::Deserializer::from_slice(value)
        .into_iter::<serde_json::Value>()
        .next()?
        .ok()?;
    Some((!id.is_null()).then_some(id))
}

fn event_tail(prefix: &[u8]) -> Option<(&[u8], &[u8])> {
    let after = prefix.strip_prefix(EVENT_PREFIX)?;
    EVENTS.into_iter().find_map(|name| {
        let rest = after.strip_prefix(name)?.strip_prefix(b"\",")?;
        Some((name, rest))
    })
}

fn is_event_field(name: &[u8], rest: &[u8]) -> bool {
    let fields: &[&[u8]] = match name {
        b"completed" => &[b"\"exit_code\":"],
        b"stream_chunk" => &[
            b"\"records\":",
            b"\"compact\":",
            b"\"stdout\":",
            b"\"stderr\":",
        ],
        b"process_spawned" => &[b"\"pid\":"],
        b"policy_blocked" => &[b"\"reason\":"],
        b"rule_triggered" => &[b"\"rule\":"],
        _ => &[],
    };
    fields.iter().any(|field| rest.starts_with(field))
}

pub fn line_id(prefix: &[u8]) -> Option<Option<serde_json::Value>> {
    match event_tail(prefix) {
        Some((name, rest)) => {
            if rest.starts_with(b"\"id\":") {
                leading_id(rest)
            } else if is_event_field(name, rest) {
                Some(None)
            } else {
                None
            }
        }
        None => {
            let rest = prefix.strip_prefix(b"{")?;
            if rest.starts_with(b"\"id\":") {
                leading_id(rest)
            } else if rest.starts_with(b"\"result\":") || rest.starts_with(b"\"error\":") {
                Some(None)
            } else {
                None
            }
        }
    }
}

pub(crate) fn answer_id(prefix: &[u8]) -> Option<Option<serde_json::Value>> {
    match event_tail(prefix) {
        Some((name, _)) if name != b"completed" => None,
        _ => line_id(prefix),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_diagnostic_never_echoes_more_than_a_few_kib_of_client_text() {
        let long = "é".repeat(100_000);
        let error = parse_params::<ExecParams>(serde_json::json!({ long.clone(): 1 })).unwrap_err();
        assert!(
            error.message.len() <= MAX_MESSAGE + 4,
            "{}",
            error.message.len()
        );
        assert!(error.message.ends_with('…'));
        assert_eq!(diag(Code::RpcParse, "short").message, "short");
    }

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
        assert_eq!(answer_id(&completed), Some(Some(id.clone())));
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
            assert_eq!(
                answer_id(&event),
                None,
                "{}",
                String::from_utf8_lossy(&event)
            );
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
        assert_eq!(answer_id(&ok), Some(Some(id)));
        assert_eq!(answer_id(&failed), Some(None));
    }

    #[test]
    fn line_id_extracts_ids_for_every_worker_line_shape_and_rejects_garbage() {
        let id = serde_json::json!("req-7");
        let events = [
            line(&RpcEvent::Completed {
                id: Some(&id),
                exit_code: Status::OK,
                duration_ms: 1,
                mutated_files_manifest: Vec::new(),
                read_files_manifest: Vec::new(),
                landlock_status: LandlockStatus::default(),
                truncated: false,
                spill_uri: None,
            }),
            line(&RpcEvent::StreamChunk {
                id: Some(&id),
                records: None,
                compact: None,
                stdout: Some("hi".into()),
                stderr: None,
            }),
            line(&RpcEvent::ProcessSpawned {
                id: Some(&id),
                pid: 42,
                argv: Vec::new(),
                cwd: String::new(),
            }),
            line(&RpcEvent::PolicyBlocked {
                id: Some(&id),
                reason: "no".into(),
                command: "x".into(),
            }),
            line(&RpcEvent::RuleTriggered {
                id: Some(&id),
                rule: "r".into(),
                matched_line: "m".into(),
            }),
            serde_json::to_vec(&RpcResponse::Ok {
                id: Some(&id),
                result: serde_json::json!({}),
            })
            .unwrap(),
            serde_json::to_vec(&RpcResponse::Err {
                id: Some(&id),
                error: diag(Code::RpcParse, "bad"),
            })
            .unwrap(),
        ];
        for bytes in events {
            assert_eq!(
                line_id(&bytes),
                Some(Some(id.clone())),
                "{}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let idless = [
            line(&RpcEvent::Completed {
                id: None,
                exit_code: Status::OK,
                duration_ms: 1,
                mutated_files_manifest: Vec::new(),
                read_files_manifest: Vec::new(),
                landlock_status: LandlockStatus::default(),
                truncated: false,
                spill_uri: None,
            }),
            line(&RpcEvent::StreamChunk {
                id: None,
                records: None,
                compact: None,
                stdout: Some("hi".into()),
                stderr: None,
            }),
            line(&RpcEvent::ProcessSpawned {
                id: None,
                pid: 42,
                argv: Vec::new(),
                cwd: String::new(),
            }),
            line(&RpcEvent::PolicyBlocked {
                id: None,
                reason: "no".into(),
                command: "x".into(),
            }),
            line(&RpcEvent::RuleTriggered {
                id: None,
                rule: "r".into(),
                matched_line: "m".into(),
            }),
            serde_json::to_vec(&RpcResponse::Ok {
                id: None,
                result: serde_json::json!({}),
            })
            .unwrap(),
            serde_json::to_vec(&RpcResponse::Err {
                id: None,
                error: diag(Code::RpcParse, "bad"),
            })
            .unwrap(),
            br#"{"id":null,"result":{}}"#.to_vec(),
        ];
        for bytes in idless {
            assert_eq!(
                line_id(&bytes),
                Some(None),
                "{}",
                String::from_utf8_lossy(&bytes)
            );
        }
        let bad = [
            br#" {"id":1,"result":{}}"#.as_slice(),
            br#"not json"#.as_slice(),
            br#"{"event":"unknown","id":1}"#.as_slice(),
            br#"{"event":"stream_chunk","foo":1,"id":"B"}"#.as_slice(),
            br#"{"foo":1,"id":"B","result":{}}"#.as_slice(),
            br#"{"id":broken,"result":{}}"#.as_slice(),
        ];
        for bytes in bad {
            assert_eq!(line_id(bytes), None, "{}", String::from_utf8_lossy(bytes));
        }
    }
}
