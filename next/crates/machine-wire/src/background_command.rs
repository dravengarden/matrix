//! Wire contract for Controller-owned Target Machine background commands
//! (`docs/antigravity-d3-background-commands.md`, Machine protocol 57+).

use serde::{Deserialize, Serialize};

/// Prefix for every background command identifier.
pub const COMMAND_ID_PREFIX: &str = "bg-";
/// Maximum duration of a single `Read` long-poll on the wait lane (30 s).
pub const MAX_READ_WAIT_MS: u64 = 30_000;
/// Maximum byte slice returned by a single `Read` call (64 KiB).
pub const MAX_READ_BYTES: usize = 65_536;
/// Maximum retained output buffer per background command (256 KiB).
pub const MAX_OUTPUT_BYTES: usize = 256 * 1024;
/// Maximum TTL allowed for a background command (4 hours).
pub const MAX_TIMEOUT_SECONDS: u64 = 14_400;
/// Default TTL for a background command (10 minutes).
pub const DEFAULT_TIMEOUT_SECONDS: u64 = 600;

/// Validate a background command identifier before using it in wire, SQL,
/// systemd unit names, or filesystem paths.
#[must_use]
pub fn valid_command_id(id: &str) -> bool {
    id.starts_with(COMMAND_ID_PREFIX)
        && id.len() > COMMAND_ID_PREFIX.len()
        && id.len() <= 96
        && id
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-' || byte == b'_')
}

/// Scope targeted by a bulk stop (`Clear`, `Close`, or account fence/revocation).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", content = "id", rename_all = "snake_case")]
pub enum Scope {
    Session(String),
    Account(String),
}

/// Controller-to-Target Machine background-command RPC.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "action", rename_all = "snake_case")]
pub enum Command {
    /// Start a background command and return synchronously once the contained
    /// transient unit is verified running (or refused pre-spawn).
    Start {
        command_id: String,
        session_id: String,
        /// Named account ID, or empty string for default/unscoped sessions.
        #[serde(default)]
        account_id: String,
        workspace_root: String,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        source_path: Option<String>,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        cwd: Option<String>,
        command: String,
        deadline_ms: i64,
    },
    /// Read bounded output (optionally long-polling up to [`MAX_READ_WAIT_MS`]).
    Read {
        command_id: String,
        #[serde(default)]
        offset: u64,
        max_bytes: usize,
        #[serde(default)]
        wait_ms: u64,
    },
    /// Start or extend a short, passive output progress lease.
    WatchProgress {
        command_id: String,
        session_id: String,
    },
    /// Stop one background command and confirm its delegated cgroup/unit exit.
    Stop { command_id: String, reason: String },
    /// Stop every active background command matching `scope`.
    StopScope { scope: Scope, reason: String },
    /// Reconcile expected Controller command IDs (writing atomic tombstones for
    /// missing expected IDs) and optionally sweep all local non-purged manifests.
    Reconcile {
        #[serde(default)]
        expected_ids: Vec<String>,
        #[serde(default)]
        include_all_manifests: bool,
    },
    /// Confirm Controller persisted terminal state so Target Machine may delete
    /// the terminal manifest and spool files.
    Purge { command_id: String },
}

impl Command {
    /// Only long-polling `Read` calls occupy the wait concurrency lane; `Start`,
    /// `Stop`, `StopScope`, `Reconcile`, `Purge`, and instant `Read(wait_ms=0)`
    /// run on the fast/control lane so lifecycle stops never queue behind reads.
    #[must_use]
    pub const fn is_wait_lane(&self) -> bool {
        matches!(self, Self::Read { wait_ms, .. } if *wait_ms > 0)
    }
}

/// Terminal state of a Target Machine background command.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum TerminalStatus {
    Completed,
    Failed,
    Expired,
    Stopped,
    Interrupted,
}

impl TerminalStatus {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Completed => "completed",
            Self::Failed => "failed",
            Self::Expired => "expired",
            Self::Stopped => "stopped",
            Self::Interrupted => "interrupted",
        }
    }
}

/// Authoritative terminal observation reported by Target Machine.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct TerminalReport {
    pub command_id: String,
    pub session_id: String,
    pub status: TerminalStatus,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub reason: Option<String>,
    pub cleanup_confirmed: bool,
    #[serde(default)]
    pub output_tail: String,
    #[serde(default)]
    pub output_total_bytes: u64,
    #[serde(default)]
    pub output_truncated: bool,
    pub finished_at_ms: i64,
}

/// One reconciled job state returned by `Command::Reconcile`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case")]
pub enum ReconcileEntry {
    Running {
        command_id: String,
        session_id: String,
        started_at_ms: i64,
        deadline_ms: i64,
        output_total_bytes: u64,
    },
    Terminal(Box<TerminalReport>),
    NotFoundTombstoned {
        command_id: String,
    },
}

/// Target Machine reply to one `MachineCommand::BackgroundCommand`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case")]
pub enum Response {
    Started {
        command_id: String,
        started_at_ms: i64,
        deadline_ms: i64,
    },
    Read {
        command_id: String,
        running: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<Box<TerminalReport>>,
        output: String,
        offset: u64,
        total_bytes: u64,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        next_offset: Option<u64>,
        truncated: bool,
    },
    WatchingProgress,
    Stopped {
        command_id: String,
        cleanup_confirmed: bool,
        #[serde(default, skip_serializing_if = "Option::is_none")]
        terminal: Option<Box<TerminalReport>>,
    },
    ScopeStopped {
        stopped_ids: Vec<String>,
        all_confirmed: bool,
    },
    Reconciled {
        entries: Vec<ReconcileEntry>,
        #[serde(default)]
        all_manifests: Vec<ReconcileEntry>,
    },
    Purged {
        command_id: String,
    },
    Refused {
        code: String,
        message: String,
    },
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn command_id_validation_rejects_traversal_and_bad_prefixes() {
        assert!(valid_command_id("bg-1234abcd_5678"));
        assert!(!valid_command_id("bg-"));
        assert!(!valid_command_id("cmd-1234"));
        assert!(!valid_command_id("bg-../escape"));
        assert!(!valid_command_id("bg-a/b"));
        assert!(!valid_command_id("bg-with space"));
    }

    #[test]
    fn wait_lane_applies_only_to_long_polling_reads() {
        assert!(
            Command::Read {
                command_id: "bg-1".into(),
                offset: 0,
                max_bytes: 1024,
                wait_ms: 1000,
            }
            .is_wait_lane()
        );
        assert!(
            !Command::Read {
                command_id: "bg-1".into(),
                offset: 0,
                max_bytes: 1024,
                wait_ms: 0,
            }
            .is_wait_lane()
        );
        assert!(
            !Command::Stop {
                command_id: "bg-1".into(),
                reason: "user".into(),
            }
            .is_wait_lane()
        );
    }
}
