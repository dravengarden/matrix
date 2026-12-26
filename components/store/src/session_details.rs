//! What is left of a session in the main Store once its queue is with an actor,
//! without the binding of its worker (`session_binding`). Every field is listed
//! once, with the group that has one writer in the ledger later ([`rows`]). The receipts
//! of a fork and of a context (`session_fork:`, `session_context:`) are not here: they
//! move in the same commits as rows of their own. Nothing writes these groups to a
//! ledger yet.

use std::collections::BTreeMap;

use serde_json::{Map, Value};

use crate::model::settings_keys as keys;

mod payload;
pub mod rows;
#[cfg(test)]
mod tests;

/// Columns that nobody changes while an actor has the session. They stay in the
/// main row as well, because other tables are joined with it.
pub const FROZEN: &[&str] = &[
    "id",
    "owner_user_id",
    "provider",
    "provider_account_id",
    "machine_id",
    "created_at_ms",
    "system",
    "origin",
];

/// Columns that a turn of the actor writes.
pub const COLUMNS: &[&str] = &[
    "workspace_id",
    "workspace_name",
    "workspace_source_path",
    "mobile_review_state",
    "required_policy_schema",
];

/// Columns that the reports of the worker write.
pub const OBSERVED: &[&str] = &["config_options", "last_usage"];

/// Settings that a turn of the actor writes, by what stands before the session's ID.
pub const SETTINGS: &[&str] = &[
    keys::DELEGATION_TASK_PREFIX,
    keys::SESSION_CAPABILITIES_PREFIX,
    keys::SESSION_CONFIG_REVERT_PREFIX,
    keys::SESSION_CONTEXT_CARRIER_PREFIX,
    keys::SESSION_CONTEXT_PAID_CONSENT_PREFIX,
    keys::SESSION_CONTEXT_ROLLOVER_PREFIX,
    keys::SESSION_CONTINUED_FROM_PREFIX,
    keys::SESSION_CREATED_BY_PREFIX,
    keys::SESSION_DELIVERY_POLICY_PREFIX,
    keys::SESSION_HANDOFF_RESUMED_PREFIX,
    // No prompt is in flight any more. What is left are the receipts of output that was
    // saved after a crash, so that none of it is stored twice.
    keys::SESSION_IN_FLIGHT_PROMPTS_PREFIX,
    keys::SESSION_MCP_DEFAULT_PREFIX,
    keys::SESSION_OWNER_TURN_LOST_PREFIX,
    keys::SESSION_PROVIDER_AUTO_UPDATE_PREFIX,
    keys::SESSION_REVIEW_EFFORT_PREFIX,
    keys::SESSION_SIDEBAR_DETACHED_PREFIX,
    keys::SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
    keys::SESSION_SOL_DELEGATION_PREFIX,
    keys::SESSION_SOL_DELEGATION_REFUSALS_PREFIX,
    keys::SESSION_SPAWNED_FROM_PREFIX,
    keys::SESSION_STARTUP_HISTORY_PREFIX,
    keys::SESSION_SUBAGENT_PARENT_PREFIX,
    keys::SESSION_SUBAGENT_POLICY_PREFIX,
    keys::SESSION_SWARM_IDENTITY_PREFIX,
    keys::SESSION_SWARM_POLICY_PREFIX,
    keys::SESSION_TOOLS_PREFIX,
    keys::SESSION_TRIGGER_PREFIX,
    keys::SESSION_TURN_BUDGET_PREFIX,
    keys::SESSION_TURN_GRANTS_PREFIX,
    keys::SESSION_UNCERTAIN_EFFECT_ACK_PREFIX,
    keys::SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
    keys::SESSION_WORKFLOW_AGENT_POLICY_PREFIX,
];

/// A table whose rows belong to one session, by its `session_id`.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Table {
    pub name: &'static str,
    /// Without the session, in the order of the rows.
    pub key: &'static [&'static str],
    pub columns: &'static [&'static str],
}

pub const AGENTS: Table = Table {
    name: "session_agents",
    key: &["agent_no"],
    columns: &[
        "state",
        "provider",
        "provider_account_id",
        "provider_version",
        "provider_generation_digest",
        "provider_auth_generation",
        "provider_behavior",
        "config_preferences",
        "execution_binding",
        "agent_session_id",
        "created_at_ms",
        "retired_at_ms",
        "uninstalled_at_ms",
        "exit_evidence",
        "agent_id",
        "agent_revision",
        "backend_id",
        "policy_digest",
        "policy_snapshot",
    ],
};

/// Columns of [`AGENTS`] that are only a copy while the agent is the active one: of
/// the session's row, its options or its binding. The ledger has them once, and the
/// way back copies them again.
pub const COPIED: &[&str] = &[
    "provider",
    "provider_account_id",
    "provider_version",
    "provider_generation_digest",
    "provider_auth_generation",
    "provider_behavior",
    "config_preferences",
    "execution_binding",
    "agent_session_id",
];

pub const SEGMENTS: Table = Table {
    name: "session_agent_segments",
    key: &["start_seq"],
    columns: &["agent_no"],
};

pub const POLICY: Table = Table {
    name: "session_policy_intents",
    key: &[],
    columns: &[
        "owner_user_id",
        "agent_id",
        "agent_revision",
        "required_policy_schema",
        "inputs",
    ],
};

pub const ACTIVE_SPEC: Table = Table {
    name: "session_active_spec",
    key: &[],
    columns: &["active_spec_id", "updated_at_ms"],
};

/// One row for each turn that is over, written with the report of its end.
pub const COMPLETIONS: Table = Table {
    name: "session_turn_completions",
    key: &["context_generation", "message_id"],
    columns: &["before_seq", "created_at_ms"],
};

pub const TABLES: &[Table] = &[AGENTS, SEGMENTS, POLICY, ACTIVE_SPEC, COMPLETIONS];

/// A row without its session, each column as stored. JSON columns are text.
pub type Row = Map<String, Value>;

/// Everything of one session that these lists name.
#[derive(Clone, Debug, PartialEq)]
pub struct Details {
    pub frozen: BTreeMap<&'static str, Value>,
    pub columns: BTreeMap<&'static str, Value>,
    pub observed: BTreeMap<&'static str, Value>,
    /// Only those that the session has.
    pub settings: BTreeMap<&'static str, Value>,
    /// In the order of [`TABLES`].
    pub rows: Vec<Vec<Row>>,
}

impl Details {
    /// `columns` and `settings` are those of the session, and `rows` those of [`TABLES`],
    /// all read at the same moment. `None` when the main Store has no such column.
    #[must_use]
    pub fn of(
        columns: &BTreeMap<String, Value>,
        settings: &BTreeMap<String, Value>,
        rows: Vec<Vec<Row>>,
    ) -> Option<Self> {
        let columns = |names: &'static [&'static str]| {
            let named = |name: &&'static str| Some((*name, columns.get(*name)?.clone()));
            names.iter().map(named).collect::<Option<_>>()
        };
        Some(Self {
            frozen: columns(FROZEN)?,
            columns: columns(COLUMNS)?,
            observed: columns(OBSERVED)?,
            settings: SETTINGS
                .iter()
                .filter_map(|name| Some((*name, settings.get(*name)?.clone())))
                .collect(),
            rows,
        })
    }

    /// The rows of one of [`TABLES`].
    #[must_use]
    pub fn rows_of(&self, table: Table) -> &[Row] {
        let at = TABLES.iter().position(|known| *known == table);
        at.and_then(|at| self.rows.get(at))
            .map_or(&[], Vec::as_slice)
    }
}
