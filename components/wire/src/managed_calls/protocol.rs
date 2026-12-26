//! Closed gateway messages. Validation is repeated at every trust boundary;
//! the CLI parser is convenience, not a server authorization boundary.

use serde::{Deserialize, Serialize};

use super::{InputError, Request, valid_id};

pub const MAX_WAIT_MS: u64 = 60_000;
pub const PEER_WAIT_MARGIN_MS: u64 = 15_000;
pub const PEER_WAIT_PROTOCOL_VERSION: u16 = 63;

// Claude Code's actual MCP tool timeout still needs measurement.
pub fn peer_wait_provider_limit(provider: &str) -> u64 {
    match provider {
        "codex" | "claude-code" | "antigravity" => MAX_WAIT_MS,
        _ => 0,
    }
}

pub fn peer_wait_requested(action: &str, arguments: &serde_json::Value) -> Option<u64> {
    if is_delegate(action, arguments) {
        return arguments["input"]["wait_ms_before_async"].as_u64();
    }
    if action != "control.apply" {
        return None;
    }
    match arguments["name"].as_str() {
        Some("queue.submit" | "sessions.create") if arguments["input"]["notify"] == true => {}
        _ => return None,
    }
    arguments["input"]["wait_ms_before_async"].as_u64()
}

fn is_delegate(action: &str, arguments: &serde_json::Value) -> bool {
    action == "control.apply" && arguments["name"] == "sessions.delegate"
}

// JSON escaping can expand a byte of the 64 KiB brief to six wire bytes.
const MAX_DELEGATE_ARGUMENT_BYTES: usize = 64 * 1024 * 6 + crate::agent_api::MAX_SOURCE_BYTES;
pub const MAX_FRAME_BYTES: usize = MAX_DELEGATE_ARGUMENT_BYTES + 4096;

#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
pub enum Action {
    Mcp {
        request: Box<crate::mcp_binding::RelayRequest>,
    },
    Capabilities {},
    Start {
        provider: String,
        request: Box<Request>,
        wait_ms: u64,
        /// One of the explicit Provider's signed configuration presets,
        /// overriding the session's choice for this call.
        #[serde(default, skip_serializing_if = "Option::is_none")]
        preset: Option<String>,
    },
    Inspect {
        call_id: String,
    },
    Wait {
        call_id: String,
        timeout_ms: u64,
    },
    Result {
        call_id: String,
    },
    Cancel {
        call_id: String,
    },
    Observe {
        request_id: String,
    },
    /// Agent API: the parent's compact status, without a program.
    AgentStatus {},
    /// One explicit domain action. The Controller owns validation, authority,
    /// idempotency and effects; this never runs caller-supplied code.
    AgentInvoke {
        action: String,
        #[serde(default)]
        arguments: serde_json::Value,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        operation: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        peer_wait_ms: Option<u64>,
    },
    /// Agent API: one read-only program run beside the Controller's state.
    AgentRead {
        code: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        language: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        format: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        timeout_ms: Option<u64>,
    },
}

impl std::fmt::Debug for Action {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ManagedCallAction([private])")
    }
}

impl Action {
    pub fn validate(&self) -> Result<(), InputError> {
        match self {
            Self::Mcp { request } => request.validate().map_err(|_| InputError::InvalidContract),
            Self::Capabilities {} => Ok(()),
            Self::Start {
                provider,
                request,
                wait_ms,
                preset,
            } => {
                if request.view_release.is_some()
                    || !matches!(
                        provider.as_str(),
                        "codex" | "claude-code" | "antigravity" | "auto"
                    )
                    || *wait_ms > MAX_WAIT_MS
                    || preset.as_ref().is_some_and(|preset| {
                        provider == "auto"
                            || preset.is_empty()
                            || preset.len() > 128
                            || !preset.bytes().all(|byte| {
                                byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | b'.')
                            })
                    })
                {
                    return Err(InputError::InvalidContract);
                }
                request.validate()?;
                if serde_json::to_vec(request)
                    .map_or(true, |bytes| bytes.len() > super::MAX_REQUEST_BYTES)
                {
                    return Err(InputError::RequestTooLarge);
                }
                Ok(())
            }
            Self::Wait {
                call_id,
                timeout_ms,
            } => {
                if valid_id(call_id) && *timeout_ms <= MAX_WAIT_MS {
                    Ok(())
                } else {
                    Err(InputError::InvalidContract)
                }
            }
            Self::Inspect { call_id } | Self::Result { call_id } | Self::Cancel { call_id } => {
                if valid_id(call_id) {
                    Ok(())
                } else {
                    Err(InputError::InvalidContract)
                }
            }
            Self::Observe { request_id } => {
                if valid_id(request_id) {
                    Ok(())
                } else {
                    Err(InputError::InvalidRequestId)
                }
            }
            Self::AgentStatus {} => Ok(()),
            Self::AgentInvoke {
                action,
                arguments,
                operation,
                peer_wait_ms,
            } => {
                // The Controller owns live operation discovery. Transport
                // validates the bounded envelope, never a frozen SDK allowlist.
                // Unknown operations still fail closed in its dispatcher.
                let max_arguments = if is_delegate(action, arguments) {
                    MAX_DELEGATE_ARGUMENT_BYTES
                } else {
                    crate::agent_api::MAX_SOURCE_BYTES
                };
                if peer_wait_ms.is_some_and(|wait| {
                    wait == 0
                        || wait > MAX_WAIT_MS
                        || peer_wait_requested(action, arguments)
                            .is_none_or(|requested| wait > requested)
                }) || !valid_id(action)
                    || !arguments.is_object()
                    || operation.as_ref().is_some_and(|id| !valid_id(id))
                    || (action == "receipts.get") != operation.is_none()
                    || serde_json::to_vec(arguments).map_or(true, |v| v.len() > max_arguments)
                {
                    return Err(InputError::InvalidContract);
                }
                Ok(())
            }
            Self::AgentRead {
                code,
                language,
                format,
                timeout_ms,
            } => {
                if code.trim().is_empty()
                    || code.len() > crate::agent_api::MAX_SOURCE_BYTES
                    || code.contains('\0')
                    || language
                        .as_deref()
                        .is_some_and(|l| !matches!(l, "ts" | "js"))
                    || format
                        .as_deref()
                        .is_some_and(|f| !matches!(f, "body" | "module"))
                    || timeout_ms.is_some_and(|ms| ms == 0 || ms > MAX_WAIT_MS)
                {
                    return Err(InputError::InvalidContract);
                }
                Ok(())
            }
        }
    }

    pub fn peer_reply_budget_ms(&self) -> Option<u64> {
        match self {
            Self::AgentInvoke {
                peer_wait_ms: Some(wait),
                ..
            } => Some((*wait).min(MAX_WAIT_MS) + PEER_WAIT_MARGIN_MS),
            _ => None,
        }
    }

    pub fn wait_ms(&self) -> u64 {
        match self {
            Self::Mcp { .. } => 30_000,
            Self::Start { wait_ms, .. } => *wait_ms,
            Self::Wait { timeout_ms, .. } => *timeout_ms,
            Self::AgentRead { timeout_ms, .. } => {
                timeout_ms.unwrap_or(crate::agent_api::DEFAULT_TIMEOUT_MS)
                    + crate::agent_api::STARTUP_MARGIN_MS
            }
            _ => 0,
        }
    }

    /// Agent API actions need a Controller that understands them; the grant
    /// says so (see [`Grant::agent_api`]).
    pub fn agent_api(&self) -> bool {
        matches!(
            self,
            Self::Mcp { .. }
                | Self::AgentStatus {}
                | Self::AgentRead { .. }
                | Self::AgentInvoke { .. }
        )
    }
}

impl Action {
    /// Call starts and explicit effects may commit before a reply is lost.
    /// Report uncertainty so callers observe receipts or retry the same identity.
    pub fn submits(&self) -> bool {
        matches!(
            self,
            Self::Mcp { .. }
                | Self::Start { .. }
                | Self::AgentInvoke {
                    operation: Some(_),
                    ..
                }
        )
    }
}

/// Controller-issued parent grant installed on the execution Machine. The id
/// is an opaque revocation handle; the Controller re-derives authority from
/// the live parent worker for every action, so possession grants nothing.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Grant {
    pub grant_id: String,
    pub parent_session_id: String,
    /// Set only by a Controller that handles Agent API actions, and only for
    /// a Machine connection whose protocol carries the field. A Machine
    /// refuses those actions locally under a grant without it, so an older
    /// Controller never receives an event it cannot decode.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_api: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub agent_actions: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub mcp: bool,
}

impl Grant {
    pub fn validate(&self) -> bool {
        valid_id(&self.grant_id) && valid_id(&self.parent_session_id)
    }
}

/// One target-owned managed child round: an immutable input snapshot plus the
/// native turn constraint the child worker forwards for exactly this call.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildRound {
    pub child_session_id: String,
    pub parent_session_id: String,
    pub call_id: String,
    pub workspace_id: String,
    /// The parent's execution directory on this Machine. The Machine checks
    /// it against its own worktree roots and registered workspaces.
    pub source_cwd: String,
    #[serde(default)]
    pub files: Vec<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub output_schema: Option<serde_json::Value>,
    pub profile: cowboy_provider_sdk::ManagedRuntimeProfile,
    /// A context ask's exported history: the round's whole workspace, with no
    /// repository capture. Sent only to Machines that negotiated
    /// `MANAGED_CONTEXT_PROTOCOL_VERSION`.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub documents: Vec<super::history::ContextDocument>,
}

impl std::fmt::Debug for ChildRound {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ManagedChildRound([private])")
    }
}

impl ChildRound {
    pub fn validate(&self) -> bool {
        [
            &self.child_session_id,
            &self.parent_session_id,
            &self.call_id,
            &self.workspace_id,
        ]
        .into_iter()
        .all(|id| valid_id(id))
            && self.child_session_id != self.parent_session_id
            && self.source_cwd.starts_with('/')
            && self.source_cwd.len() <= 4096
            && !self.source_cwd.contains('\0')
            && self.files.len() <= 32
            && self.files.iter().all(|file| super::relative_file(file))
            && super::history::valid_documents(&self.documents)
            && (self.documents.is_empty()
                || (self.files.is_empty()
                    && self.output_schema.is_none()
                    && self.profile == cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1))
            && self.output_schema.as_ref().is_none_or(|schema| {
                super::OutputFormat::JsonSchema {
                    schema: schema.clone(),
                }
                .validate()
            })
    }
}

/// Target receipt for a prepared round. `cwd` is stable for the child; the
/// input revision identifies the exact captured content of this round.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChildPrepared {
    pub cwd: String,
    pub input_revision: String,
    pub head: String,
    pub index_tree: String,
    pub worktree_tree: String,
    /// The requested files' blobs in the captured working tree, so a reader
    /// can tell whether a finding still describes today's file. Machines
    /// that predate it send none.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<PreparedFile>,
}

/// One requested file as captured: its path and its blob in the snapshot.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PreparedFile {
    pub path: String,
    pub blob: String,
}

impl PreparedFile {
    /// The bound a call record keeps: as many files as a request may name.
    pub const MAX: usize = 32;

    #[must_use]
    pub fn validate(&self) -> bool {
        !self.path.is_empty()
            && self.path.len() <= 4096
            && !self.path.contains('\0')
            && !self.path.starts_with('/')
            && matches!(self.blob.len(), 40 | 64)
            && self
                .blob
                .bytes()
                .all(|byte| matches!(byte, b'0'..=b'9' | b'a'..=b'f'))
    }
}

// Never derive Debug: this envelope contains a private local capability.
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalRequest {
    pub schema: u16,
    pub capability: String,
    pub action: Action,
}

impl LocalRequest {
    pub fn parse(bytes: &[u8]) -> Result<Self, InputError> {
        if bytes.len() > MAX_FRAME_BYTES {
            return Err(InputError::RequestTooLarge);
        }
        let request: Self =
            serde_json::from_slice(bytes).map_err(|_| InputError::InvalidContract)?;
        if request.schema != 1 {
            return Err(InputError::UnsupportedSchema);
        }
        if !valid_capability(&request.capability) {
            return Err(InputError::InvalidContract);
        }
        request.action.validate()?;
        Ok(request)
    }
}

pub fn valid_capability(value: &str) -> bool {
    value.len() == 64
        && value
            .bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn raw_gateway_clients_cannot_bypass_cli_limits_or_inject_identity() {
        let valid = json!({"schema":1,"capability":"a".repeat(64),"action":{"kind":"wait","call_id":"call-1","timeout_ms":60000}});
        assert!(LocalRequest::parse(&serde_json::to_vec(&valid).unwrap()).is_ok());
        for action in [
            json!({"kind":"wait","call_id":"call-1","timeout_ms":60001}),
            json!({"kind":"inspect","call_id":"../another-parent"}),
            json!({"kind":"capabilities","parent_session_id":"victim"}),
        ] {
            let mut value = valid.clone();
            value["action"] = action;
            assert!(LocalRequest::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        }
        let mut value = valid.clone();
        value["parent_session_id"] = json!("victim");
        assert!(LocalRequest::parse(&serde_json::to_vec(&value).unwrap()).is_err());
        value = valid;
        value["capability"] = json!("a".repeat(63));
        assert!(LocalRequest::parse(&serde_json::to_vec(&value).unwrap()).is_err());
    }
}

#[cfg(test)]
mod preset_tests {
    use super::*;
    use serde_json::json;

    fn start(provider: &str, preset: Option<&str>) -> Action {
        let mut value = json!({
            "kind": "start",
            "provider": provider,
            "wait_ms": 0,
            "request": {
                "schema": 1,
                "request_id": "r-1",
                "purpose": "review",
                "instruction": "review",
                "context": {"scope": "current-worktree"},
                "access": "read-only",
                "conversation": {"mode": "fresh"},
            },
        });
        if let Some(preset) = preset {
            value["preset"] = json!(preset);
        }
        serde_json::from_value(value).unwrap()
    }

    #[test]
    fn a_preset_names_one_explicit_agent_preset() {
        assert!(start("codex", None).validate().is_ok());
        assert!(start("codex", Some("astra-high")).validate().is_ok());
        // Preset ids belong to one Provider; Auto has none to pick from.
        assert!(start("auto", Some("astra-high")).validate().is_err());
        assert!(start("codex", Some("")).validate().is_err());
        assert!(start("codex", Some("astra high")).validate().is_err());
        // An absent preset stays off the wire for older gateways.
        let wire = serde_json::to_value(start("codex", None)).unwrap();
        assert!(wire.get("preset").is_none());
    }
}

#[cfg(test)]
mod peer_wait_tests {
    use super::*;

    #[test]
    fn peer_wait_delegate_negotiates_with_implicit_notify() {
        let arguments =
            serde_json::json!({"name":"sessions.delegate","input":{"wait_ms_before_async":4000}});
        assert_eq!(peer_wait_requested("control.apply", &arguments), Some(4000));
        assert_eq!(peer_wait_requested("control.read", &arguments), None);
        let validate = |wait| {
            Action::AgentInvoke {
                action: "control.apply".into(),
                arguments: arguments.clone(),
                operation: Some("delegate-1".into()),
                peer_wait_ms: wait,
            }
            .validate()
        };
        assert!(validate(Some(4000)).is_ok());
        assert!(validate(Some(4001)).is_err());
        assert!(validate(None).is_ok());
    }

    #[test]
    fn peer_wait_provider_limits_use_the_callers_provider() {
        for provider in ["codex", "claude-code", "antigravity"] {
            assert_eq!(peer_wait_provider_limit(provider), 60_000);
        }
        for provider in ["codex-deepseek", "claude-deepseek", "other", ""] {
            assert_eq!(peer_wait_provider_limit(provider), 0);
        }
    }
}
