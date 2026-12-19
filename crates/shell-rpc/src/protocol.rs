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
    #[serde(default, deserialize_with = "scalar")]
    session_id: Scalar,
    #[serde(default, deserialize_with = "scalar")]
    auto_create: Scalar,
}

#[derive(Default)]
enum Scalar {
    #[default]
    Absent,
    Text(String),
    Flag(bool),
    Other,
}

struct ScalarVisitor;

impl<'de> serde::de::Visitor<'de> for ScalarVisitor {
    type Value = Scalar;

    fn expecting(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("any JSON value")
    }

    fn visit_str<E>(self, v: &str) -> Result<Scalar, E> {
        Ok(Scalar::Text(v.to_string()))
    }

    fn visit_bool<E>(self, v: bool) -> Result<Scalar, E> {
        Ok(Scalar::Flag(v))
    }

    fn visit_unit<E>(self) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_i64<E>(self, _: i64) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_u64<E>(self, _: u64) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_f64<E>(self, _: f64) -> Result<Scalar, E> {
        Ok(Scalar::Other)
    }

    fn visit_seq<A: serde::de::SeqAccess<'de>>(self, mut seq: A) -> Result<Scalar, A::Error> {
        while seq.next_element::<serde::de::IgnoredAny>()?.is_some() {}
        Ok(Scalar::Other)
    }

    fn visit_map<A: serde::de::MapAccess<'de>>(self, mut map: A) -> Result<Scalar, A::Error> {
        while map
            .next_entry::<serde::de::IgnoredAny, serde::de::IgnoredAny>()?
            .is_some()
        {}
        Ok(Scalar::Other)
    }
}

fn scalar<'de, D: serde::Deserializer<'de>>(deserializer: D) -> Result<Scalar, D::Error> {
    deserializer.deserialize_any(ScalarVisitor)
}

pub(crate) struct Route {
    pub session_id: Option<String>,
    pub auto_create: bool,
}

impl Envelope {
    pub(crate) fn id(&self) -> Result<Option<serde_json::Value>, StructuredDiagnostic> {
        let Some(raw) = &self.id else {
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

    pub(crate) fn route(&self) -> Result<Route, StructuredDiagnostic> {
        let routing: Routing = self
            .params
            .as_ref()
            .and_then(|raw| serde_json::from_str(raw.get()).ok())
            .unwrap_or_default();
        let session_id = match routing.session_id {
            Scalar::Text(sid) if sid.len() > MAX_SESSION_ID => {
                return Err(diag(
                    Code::RpcParams,
                    format!("session_id is longer than {MAX_SESSION_ID} bytes"),
                ));
            }
            Scalar::Text(sid) => Some(sid),
            _ => None,
        };
        Ok(Route {
            session_id,
            auto_create: matches!(routing.auto_create, Scalar::Flag(true)),
        })
    }

    pub(crate) fn params<T: serde::de::DeserializeOwned>(&self) -> Result<T, StructuredDiagnostic> {
        let text = self.params.as_ref().map_or("null", |raw| raw.get());
        let text = if text == "null" { "{}" } else { text };
        serde_json::from_str(text).map_err(|e| diag(Code::RpcParams, without_position(&e)))
    }
}

pub(crate) fn salvage_id(line: &str) -> Option<serde_json::Value> {
    #[derive(Deserialize)]
    struct Addressed {
        id: Option<Box<serde_json::value::RawValue>>,
    }
    let raw = serde_json::from_str::<Addressed>(line).ok()?.id?;
    if raw.get().len() > MAX_ID {
        return None;
    }
    serde_json::from_str(raw.get()).ok()
}

fn without_position(error: &serde_json::Error) -> String {
    let text = error.to_string();
    match text.rsplit_once(" at line ") {
        Some((message, _)) => message.to_string(),
        None => text,
    }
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

pub(crate) fn answer_id(prefix: &[u8]) -> Option<Option<serde_json::Value>> {
    let rest = match prefix.strip_prefix(EVENT_PREFIX) {
        Some(event) => event.strip_prefix(b"completed\",")?,
        None => prefix.strip_prefix(b"{")?,
    };
    let id = rest.strip_prefix(b"\"id\":").and_then(|value| {
        serde_json::Deserializer::from_slice(value)
            .into_iter::<serde_json::Value>()
            .next()?
            .ok()
    });
    Some(id.filter(|id| !id.is_null()))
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
}
