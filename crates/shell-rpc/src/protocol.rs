use serde::{Deserialize, Serialize};
use shell_kernel::{LandlockStatus, SandboxPolicy};
use shell_value::{Records, Status, StructuredDiagnostic};

#[derive(Debug, Clone, Deserialize)]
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
