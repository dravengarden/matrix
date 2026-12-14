//! Types and markers shared by the restartable control plane and detached ACP
//! workers. Keeping this boundary small lets worker-generation hashing ignore
//! unrelated Hub/API edits without relying on a hand-waved compatibility rule.

use serde::{Deserialize, Serialize};

/// Provider/session status as shown in the session list.
#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq)]
#[serde(rename_all = "snake_case")]
pub enum Status {
    /// Agent subprocess spawning / ACP handshake in flight.
    Starting,
    /// Session established; idle, ready for a prompt.
    Running,
    /// A prompt or a provider-reported autonomous continuation is being processed.
    Busy,
    /// Agent exited cleanly (or was stopped).
    Exited,
    /// Agent crashed / the ACP connection failed.
    Crashed,
    /// A turn had no surviving worker during control-plane restore.
    Interrupted,
}

/// Latest provider-reported usage for one ACP session. `raw` preserves optional
/// standard fields (`cost`) and provider extensions (`_meta`) without teaching
/// the worker protocol every provider's private schema.
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
pub struct SessionUsage {
    pub used: u64,
    pub size: u64,
    #[serde(default)]
    pub raw: serde_json::Value,
    #[serde(default)]
    pub observed_at_ms: i64,
    /// Epoch ms of a completed compaction that this reading predates. The
    /// counters stay only as history: the compacted context's size is
    /// unknown until the agent's next `usage_update`, which replaces the
    /// whole reading and so clears this. Persisted with the reading.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub compacted_at_ms: Option<i64>,
}

impl SessionUsage {
    /// Whether a completed compaction made this reading history.
    #[must_use]
    pub fn stale_after_compaction(&self) -> bool {
        self.compacted_at_ms.is_some()
    }
}

pub use crate::runtime_wire::TurnUsage;

/// A normalized session event fanned out to clients.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Event {
    /// A serialized ACP `SessionUpdate`.
    Update { update: serde_json::Value },
    PermissionRequest {
        request_id: String,
        tool_call: serde_json::Value,
        options: serde_json::Value,
    },
    PermissionResolved {
        request_id: String,
        option_id: Option<String>,
    },
    Lifecycle {
        status: Status,
        detail: Option<String>,
    },
    TurnEnd {
        stop_reason: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        usage: Option<TurnUsage>,
    },
}

/// Retired synthetic-continuation marker. Kept only to classify historical
/// events and purge queued rows written by older controllers.
pub const LEGACY_AUTO_CONTINUE_PREFIX: &str = "__cont__";
pub const SCHED_PREFIX: &str = "__sched__";
pub const WAKEUP_PREFIX: &str = "__wake__";
/// A Controller notice telling a parent that its opted-in managed call ended.
/// It is a client-style id so the Hub deduplicates a repeated notice against
/// the queue, recent dispatches and the transcript.
pub const CALL_NOTICE_PREFIX: &str = "call-notice:";
/// A Controller notice telling a session that one of its Target Machine
/// background commands terminated. Shares the exact durable delivery state
/// machine and deduplication semantics as [`CALL_NOTICE_PREFIX`].
pub const BG_COMMAND_NOTICE_PREFIX: &str = "bg-command-notice:";
/// A Controller notice telling a parent session that one of its durable
/// Tier B subagents settled a turn (`subagent-notice:<subagent_id>:<turn_seq>`).
/// Shares the exact durable delivery state machine and deduplication semantics
/// as [`CALL_NOTICE_PREFIX`].
pub const SUBAGENT_NOTICE_PREFIX: &str = "subagent-notice:";
/// Durable Cowboy-hosted Swarm wakeup notice prefix (`swarm-notice:<swarm_id>:<participant_id>:<wake_generation>`).
pub const SWARM_NOTICE_PREFIX: &str = "swarm-notice:";
/// Durable Target-hosted workflow completion notice prefix (`workflow-notice:<workflow_id>`).
pub const WORKFLOW_NOTICE_PREFIX: &str = "workflow-notice:";

/// A Controller notice telling a session that the turn of a prompt it sent
/// to another session ended (`session-notice:<target>:<prompt>`, waves,
/// reminders and signal digests). Durable in `peer_notices` since S3.
pub const PEER_NOTICE_PREFIX: &str = "session-notice:";
/// A Controller notice telling a parent that a pre-admission deferred managed
/// call was declined or failed to start
/// (`approval-notice:<approval_id>:<declined|failed>`), durable in
/// `approval_notices`.
pub const APPROVAL_NOTICE_PREFIX: &str = "approval-notice:";

/// Exhaustive classification of Controller-tracked durable completion notices.
/// Using an enum ensures every notice-routing, recovery, and origin site
/// handles all notice tables without missed prefix branches.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum NoticeKind {
    Call,
    BackgroundCommand,
    Subagent,
    Swarm,
    Workflow,
    Peer,
    Approval,
}

impl NoticeKind {
    /// Every durable notice ledger, in a stable order.
    pub const ALL: [Self; 7] = [
        Self::Call,
        Self::BackgroundCommand,
        Self::Subagent,
        Self::Swarm,
        Self::Workflow,
        Self::Peer,
        Self::Approval,
    ];

    #[must_use]
    pub fn from_cmid(cmid: &str) -> Option<Self> {
        Self::ALL
            .into_iter()
            .find(|kind| cmid.starts_with(kind.prefix()))
    }

    #[must_use]
    pub const fn prefix(self) -> &'static str {
        match self {
            Self::Call => CALL_NOTICE_PREFIX,
            Self::BackgroundCommand => BG_COMMAND_NOTICE_PREFIX,
            Self::Subagent => SUBAGENT_NOTICE_PREFIX,
            Self::Swarm => SWARM_NOTICE_PREFIX,
            Self::Workflow => WORKFLOW_NOTICE_PREFIX,
            Self::Peer => PEER_NOTICE_PREFIX,
            Self::Approval => APPROVAL_NOTICE_PREFIX,
        }
    }

    #[must_use]
    pub const fn echo_like(self) -> &'static str {
        match self {
            Self::Call => "call-notice:%",
            Self::BackgroundCommand => "bg-command-notice:%",
            Self::Subagent => "subagent-notice:%",
            Self::Swarm => "swarm-notice:%",
            Self::Workflow => "workflow-notice:%",
            Self::Peer => "session-notice:%",
            Self::Approval => "approval-notice:%",
        }
    }

    /// The trusted `DeliveryOrigin::Cowboy { source }` values a dispatch of
    /// this notice kind carries. Legacy adoption and echo settlement of the
    /// S3 ledgers require one of these on an authoritative dispatch record.
    #[must_use]
    pub const fn cowboy_sources(self) -> &'static [&'static str] {
        match self {
            Self::Call => &["managed_call"],
            Self::BackgroundCommand => &["background_command"],
            Self::Subagent => &["subagent"],
            Self::Swarm => &["swarm"],
            Self::Workflow => &["workflow"],
            Self::Peer => &["session_notice"],
            Self::Approval => &["managed_call", "approval_notice"],
        }
    }

    /// Whether the notice ledger keys delivery on
    /// `COALESCE(delivery_cmid, completion_id)` and requires trusted Cowboy
    /// dispatch provenance for echo settlement (the S3 ledgers).
    #[must_use]
    pub const fn rebindable(self) -> bool {
        matches!(self, Self::Peer | Self::Approval)
    }

    /// Whether the Controller runtime delivers this kind through the durable
    /// notice claim/recovery path. Peer and approval ledgers exist in the
    /// store since S3 Wave 1; their runtime cutover lands separately, and
    /// until then those notices keep the legacy queue path.
    #[must_use]
    pub const fn runtime_ledger(self) -> bool {
        !self.rebindable()
    }
}

/// Returns true when `cmid` is a Controller-tracked durable completion notice
/// in any of the seven ledgers.
#[must_use]
pub fn is_tracked_notice_cmid(cmid: &str) -> bool {
    NoticeKind::from_cmid(cmid).is_some()
}

/// Returns true when the Controller runtime delivers `cmid` through the
/// durable notice claim/recovery path ([`NoticeKind::runtime_ledger`]).
#[must_use]
pub fn is_runtime_ledger_notice_cmid(cmid: &str) -> bool {
    NoticeKind::from_cmid(cmid).is_some_and(NoticeKind::runtime_ledger)
}

/// Returns true when a client-authored message or operation ID uses a
/// reserved completion-notice namespace (all seven ledgers, including
/// `session-notice:` and `approval-notice:`) or embeds a NUL byte that
/// persistence would strip (which could otherwise forge a tracked notice
/// after storage).
#[must_use]
pub fn is_reserved_call_notice_cmid(raw: &str) -> bool {
    raw.contains('\0') || is_tracked_notice_cmid(raw)
}

/// Internal-routing variant of [`is_reserved_call_notice_cmid`] limited to
/// the ledgers the runtime already delivers durably.
#[must_use]
pub fn is_runtime_reserved_notice_cmid(raw: &str) -> bool {
    raw.contains('\0') || is_runtime_ledger_notice_cmid(raw)
}

/// A peer watch advisory reminder. Its waiting evidence expires on restart.
#[must_use]
pub fn is_peer_reminder_cmid(cmid: &str) -> bool {
    cmid.strip_prefix(PEER_NOTICE_PREFIX)
        .and_then(|id| id.rsplit_once(':'))
        .is_some_and(|(_, suffix)| matches!(suffix, "r1" | "r2" | "r3"))
}

#[cfg(test)]
mod usage_tests {
    use super::*;
    use agent_client_protocol::v1::schema::Usage;

    #[test]
    fn turn_usage_normalizes_cache_without_double_counting_reasoning() {
        let fresh = Usage::new(1110, 80, 110)
            .cached_read_tokens(900)
            .cached_write_tokens(20)
            .thought_tokens(50);
        let usage = TurnUsage::from_acp(&fresh).unwrap();
        assert_eq!(usage.input_tokens, 1000);
        assert_eq!(usage.uncached_input_tokens, Some(100));
        assert_eq!(usage.total_tokens, usage.input_tokens + usage.output_tokens);
        let mut inclusive = fresh.clone();
        inclusive.input_tokens = 1000;
        assert_eq!(TurnUsage::from_acp(&inclusive), Some(usage));
        inclusive.total_tokens = 1090;
        assert!(TurnUsage::from_acp(&inclusive).is_none());
        inclusive = fresh;
        inclusive.thought_tokens = Some(111);
        assert!(TurnUsage::from_acp(&inclusive).is_none());
        let unknown_cache = TurnUsage::from_acp(&Usage::new(110, 100, 10)).unwrap();
        assert_eq!(unknown_cache.cached_input_tokens, None);
        assert_eq!(unknown_cache.uncached_input_tokens, None);
    }

    #[test]
    fn old_turns_keep_unknown_usage_and_new_turns_survive_serialization() {
        let old = r#"{"kind":"turn_end","stop_reason":"end_turn"}"#;
        let event: Event = serde_json::from_str(old).unwrap();
        assert!(matches!(event, Event::TurnEnd { usage: None, .. }));
        assert_eq!(serde_json::to_string(&event).unwrap(), old);
        let usage = TurnUsage::from_acp(&Usage::new(100, 90, 10)).unwrap();
        let event = Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: Some(usage),
        };
        let restored: Event = serde_json::from_value(serde_json::to_value(event).unwrap()).unwrap();
        assert!(matches!(restored, Event::TurnEnd { usage: Some(value), .. } if value == usage));
    }
}
