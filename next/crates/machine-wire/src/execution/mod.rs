//! Protocol 81 execution lane adapted from Matrix 68e580ad7ad79c634f211474a3e522253b27a265.
//! Decode before the general event reader. Only the authenticated line owns routing.
mod colocated;
pub use colocated::*;
mod environment;
pub mod protocol;
use crate::{FromPeer, Rejected, Rule};
pub use environment::*;
use protocol::{Command, RuntimeReply, RuntimeRequest};
use serde::{Deserialize, Serialize};

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Request {
    pub service_id: String,
    pub machine_id: String,
    pub action: Action,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    CloseManagedChild {
        child_session_id: String,
    },
    PrepareManagedRound {
        round: Box<ImageRound>,
    },
    /// Whether what a call names can be copied, before it is accepted.
    PreflightManagedRound {
        preflight: Box<RoundPreflight>,
    },
    DeliverManagedArtifact {
        delivery: Box<ImageDelivery>,
    },
    /// Only for the checkout of a session that was deleted for good.
    WorktreeCleanup {
        operation: Cleanup,
    },
    InstallCallGateway {
        grant: crate::Grant,
    },
    RevokeCallGateway {
        grant: crate::Grant,
    },
    Inventory,
    Recover {
        session_id: String,
        intent: Box<RecoveryV1>,
    },
    PrepareRuntime {
        session_id: String,
    },
    Prepare {
        session_id: String,
        workspace_id: String,
        runtime: RuntimeLocation,
    },
    Call {
        session_id: String,
        binding: Box<BindingV1>,
        command: Command,
    },
    Close {
        session_id: String,
        binding: Box<BindingV1>,
    },
    /// Of a workspace whose binding never arrived.
    AbandonPreparation {
        session_id: String,
        preparation: Box<PreparationV1>,
    },
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Cleanup {
    Inspect { session_id: Option<String> },
    Reclaim { candidate: WorktreeCandidate },
}

/// A checkout as the Machine sees it now. It refuses to remove another one,
/// and one with work that is not saved elsewhere.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct WorktreeCandidate {
    pub session_id: String,
    pub runtime: String,
    pub incarnation: String,
    pub root_identity: String,
    pub journaled: bool,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Response {
    ManagedRound { prepared: PreparedImage },
    ManagedRoundRefused { code: String },
    ManagedRoundPreflight { refused: Option<String> },
    ManagedArtifact { path: String },
    Worktrees { candidates: Vec<WorktreeCandidate> },
    CleanupAccepted,
    CallGateway,
    Inventory { executor: Option<ExecutorInventory> },
    RuntimePrepared { runtime: RuntimeLocation },
    Prepared { binding: Box<BindingV1> },
    EnvironmentRefused { refused: Refused },
    Call { response: protocol::Response },
    Closed,
    Refused { reason: Refusal },
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Refused {
    pub field: String,
    pub reason: String,
}
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExecutorInventory {
    pub protocol: u16,
    pub digest: String,
    pub version: String,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Refusal {
    Unavailable,
    InvalidRequest,
    IdentityMismatch,
    WorkspaceUnavailable,
    EnvironmentLost,
    PreparationFailed,
    Capacity,
}

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Frame {
    Runtime { frame: Runtime },
    Command { command: Control },
    Event { event: Event },
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case", deny_unknown_fields)]
pub enum Runtime {
    ExecutionRequest { request: Box<RuntimeRequest> },
    ExecutionReply { reply: Box<RuntimeReply> },
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "command", rename_all = "snake_case", deny_unknown_fields)]
pub enum Control {
    Execution {
        request_id: String,
        request: Box<Request>,
    },
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "event", rename_all = "snake_case", deny_unknown_fields)]
pub enum Event {
    ExecutionResponse {
        request_id: String,
        response: Box<Response>,
    },
}

impl Frame {
    pub fn is_execution(text: &str) -> bool {
        crate::codec::parse::<serde_json::Value>(text).is_ok_and(|v| {
            (v["type"] == "runtime" && v["frame"]["type"] == "execution_request")
                || (v["type"] == "event" && v["event"]["event"] == "execution_response")
        })
    }
    /// After recording rejected input privately, answer an unsupported worker
    /// request if the framing and correlation are intact. Never route its data.
    pub fn refusal(text: &str) -> Option<Self> {
        let value: serde_json::Value = crate::codec::parse(text).ok()?;
        if value.get("type")? != "runtime" || value.pointer("/frame/type")? != "execution_request" {
            return None;
        }
        let request = value.pointer("/frame/request")?;
        let binding: BindingV1 = serde_json::from_value(request.get("binding")?.clone()).ok()?;
        binding.validate().ok()?;
        let reply = RuntimeReply {
            session_id: request.get("session_id")?.as_str()?.into(),
            worker_epoch: request.get("worker_epoch")?.as_str()?.into(),
            request_id: request.get("request_id")?.as_str()?.into(),
            scope: protocol::Scope::from_binding(&binding),
            response: Response::Refused {
                reason: Refusal::InvalidRequest,
            },
        };
        Some(Self::Runtime {
            frame: Runtime::ExecutionReply {
                reply: Box::new(reply),
            },
        })
    }

    pub fn decode(peer: FromPeer, text: &str) -> Result<Self, Rejected<'_>> {
        let reject = |rule| Rejected { rule, raw: text };
        if text.len() > protocol::MAX_FRAME_BYTES {
            return Err(reject(Rule::Size));
        }
        let value: Self = crate::codec::parse(text)?;
        let from = match &value {
            Self::Runtime {
                frame: Runtime::ExecutionRequest { .. },
            }
            | Self::Event { .. } => FromPeer::Machine,
            _ => FromPeer::Controller,
        };
        if from != peer {
            return Err(reject(Rule::Direction));
        }
        Ok(value)
    }
    pub fn encode(&self) -> Result<String, Rule> {
        let text = serde_json::to_string(self).map_err(|_| Rule::Shape)?;
        if text.len() > protocol::MAX_FRAME_BYTES {
            return Err(Rule::Size);
        }
        crate::codec::check_json(&text)?;
        Ok(text)
    }
}

/// One round of a managed child. The Machine makes what the child reads from
/// `source_cwd`, or only from the documents. A picture has neither a schema
/// nor documents.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageRound {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub call_id: String,
    pub workspace_id: String,
    pub source_cwd: String,
    pub profile: ImageProfile,
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<RoundDocument>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundPreflight {
    pub cwd: String,
    pub root: Option<String>,
    pub base: Option<String>,
    pub files: Vec<String>,
    pub review: bool,
}
/// Written as `history/<name>` in the folder of the child.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct RoundDocument {
    pub name: String,
    pub text: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedImage {
    pub cwd: String,
    pub input_revision: String,
    pub head: String,
    pub index_tree: String,
    pub worktree_tree: String,
    #[serde(default)]
    pub files: Vec<serde_json::Value>,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageDelivery {
    pub parent_session_id: String,
    pub child_session_id: String,
    pub call_id: String,
    pub artifact: ImageArtifact,
    pub data: String,
}
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ImageArtifact {
    pub id: String,
    pub sha256: String,
    pub mime_type: String,
    pub bytes: usize,
    pub width: u32,
    pub height: u32,
    pub url: String,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn protocol_envelope_and_direction() {
        let text = r#"{"type":"command","command":{"command":"execution","request_id":"r","request":{"service_id":"s","machine_id":"code","action":{"kind":"prepare","session_id":"n-test","workspace_id":"project","runtime":{"machine_id":"worker","cwd":"/runtime"}}}}}"#;
        let frame = Frame::decode(FromPeer::Controller, text).unwrap();
        assert_eq!(frame.encode().unwrap(), text);
        assert!(Frame::decode(FromPeer::Machine, text).is_err());
        let response = r#"{"type":"event","event":{"event":"execution_response","request_id":"r","response":{"kind":"closed"}}}"#;
        assert!(Frame::decode(FromPeer::Machine, response).is_ok());
        let duplicate = response.replace("\"r\"", "\"r\",\"request_id\":\"s\"");
        assert!(Frame::decode(FromPeer::Machine, &duplicate).is_err());
    }
}
