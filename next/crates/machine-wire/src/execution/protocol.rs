//! Protocol 81 subset adapted from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.
use super::BindingV1;
use serde::{Deserialize, Serialize};

// Leave envelope headroom below the enrolled WebSocket's 16 MiB frame bound.
// This carries ordinary multi-megabyte screenshots without another tool turn.
pub const MAX_FRAME_BYTES: usize = 14 * 1024 * 1024;
pub const MAX_WAIT_MS: u64 = 20_000;

/// Private worker-to-Service request. Only the enrolled runtime Machine may
/// forward it, and both brokers validate the original session and worker epoch.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeRequest {
    pub session_id: String,
    pub worker_epoch: String,
    pub request_id: String,
    pub binding: BindingV1,
    pub command: Command,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RuntimeReply {
    pub session_id: String,
    pub worker_epoch: String,
    pub request_id: String,
    pub scope: Scope,
    pub response: super::Response,
}

impl std::fmt::Debug for RuntimeRequest {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExecutionRequest([private])")
    }
}

impl std::fmt::Debug for RuntimeReply {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ExecutionReply([private])")
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Scope {
    pub binding_id: String,
    pub revision: u64,
    pub incarnation: String,
}

impl Scope {
    pub fn from_binding(binding: &BindingV1) -> Self {
        Self {
            binding_id: binding.id.clone(),
            revision: binding.revision,
            incarnation: binding.environment.incarnation.clone(),
        }
    }
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    Describe,
    Shutdown,
    Invoke {
        invocation: Invocation,
        wait_ms: u64,
    },
    Observe {
        operation_id: String,
        wait_ms: u64,
    },
    Events {
        after: u64,
        wait_ms: u64,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Invocation {
    /// Caller retains this identity through disconnects. Transport correlation
    /// IDs and native JSON-RPC IDs are not effect identities.
    pub operation_id: String,
    pub method: String,
    pub params: serde_json::Value,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    Closed,
    Ready {
        scope: Scope,
        initialization: serde_json::Value,
        event_cursor: u64,
    },
    Operation {
        outcome: Outcome,
    },
    Events {
        events: Vec<Event>,
        through: u64,
    },
    Refused {
        reason: Refusal,
    },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
pub enum Outcome {
    Pending,
    /// Backend result or error, with its private correlation ID removed.
    Completed {
        reply: serde_json::Value,
    },
    /// The keeper admitted the call, but cannot prove its final effect. Never
    /// replay it. Loss of retained bytes is distinct from a missing operation.
    Unknown,
    ResultExpired,
    Missing,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Event {
    pub sequence: u64,
    pub message: serde_json::Value,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Unauthorized,
    InvalidRequest,
    EnvironmentLost,
    WorkspaceChanged,
    OperationConflict,
    Capacity,
    CursorExpired,
}

pub fn valid_operation_id(value: &str) -> bool {
    !value.is_empty()
        && value.len() <= 128
        && value
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_'))
}

impl Invocation {
    pub fn validate(&self) -> bool {
        valid_operation_id(&self.operation_id)
            && !self.method.is_empty()
            && self.method.len() <= 128
            && self
                .method
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || b"/_".contains(&byte))
            && !matches!(self.method.as_str(), "initialize" | "initialized")
            && self.params.is_object()
            && serde_json::to_vec(self).is_ok_and(|bytes| bytes.len() <= MAX_FRAME_BYTES / 2)
    }
}
