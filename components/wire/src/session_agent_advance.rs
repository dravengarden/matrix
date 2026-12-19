//! Protocol-73 session-agent advance receipts.

use serde::{Deserialize, Serialize};

use crate::{
    provider_account::ProviderAccountId,
    session_agent_key::{CurrentAgentJournal, SessionAgentKey},
};

/// Only immutable identity belongs in an advance reference. Provider release
/// pins and authentication generations may change within the same agent.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AgentRef {
    pub agent_no: u32,
    pub provider: String,
    pub provider_account_id: ProviderAccountId,
}

impl AgentRef {
    pub fn key(&self, session_id: impl Into<String>) -> SessionAgentKey {
        SessionAgentKey::new(session_id, self.agent_no)
    }
}

/// All three facts must be established under the session lifecycle gate
/// before the Machine may persist an advance receipt.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ExitProof {
    pub tree_exited: bool,
    pub stops_settled: bool,
    pub admission_released: bool,
}

impl ExitProof {
    pub const fn complete(&self) -> bool {
        self.tree_exited && self.stops_settled && self.admission_released
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AdvanceReceipt {
    pub operation_id: String,
    pub from: AgentRef,
    pub to: AgentRef,
    pub from_exit: ExitProof,
}

/// Current agent and the last applied advance, or just durable abort evidence
/// before the first advance. Never recycle an operation identity when a
/// session activates a previously retired agent again.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Journal {
    pub schema: u16,
    pub session_id: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub current: Option<AgentRef>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub last: Option<AdvanceReceipt>,
    #[serde(default)]
    pub aborted: Vec<String>,
    /// A superseded applied identity cannot be re-applied after switching
    /// back to its source agent. Like abort tombstones these are never evicted.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub superseded: Vec<String>,
}

impl Journal {
    pub fn empty(session_id: String) -> Self {
        Self {
            schema: 1,
            session_id,
            current: None,
            last: None,
            aborted: Vec::new(),
            superseded: Vec::new(),
        }
    }

    pub fn current_key(&self) -> SessionAgentKey {
        SessionAgentKey::current(&self.session_id, self)
    }

    pub fn matches_source(&self, from: &AgentRef) -> bool {
        self.current
            .as_ref()
            .map_or(from.agent_no == 1, |current| current == from)
    }
}

impl CurrentAgentJournal for Journal {
    fn session_id(&self) -> &str {
        &self.session_id
    }
    fn current_agent_no(&self) -> u32 {
        self.current.as_ref().map_or(1, |agent| agent.agent_no)
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "status", rename_all = "snake_case")]
pub enum Outcome {
    Advanced {
        receipt: AdvanceReceipt,
    },
    AlreadyAdvanced {
        receipt: AdvanceReceipt,
    },
    Aborted,
    Observed {
        journal: Journal,
    },
    Conflict {
        current: Option<AgentRef>,
        last: Option<AdvanceReceipt>,
    },
    Refused {
        pre_effect: bool,
        reason: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exit_proof_requires_every_fact() {
        for mask in 0..8 {
            let proof = ExitProof {
                tree_exited: mask & 1 != 0,
                stops_settled: mask & 2 != 0,
                admission_released: mask & 4 != 0,
            };
            assert_eq!(proof.complete(), mask == 7);
        }
    }
}
