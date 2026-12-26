//! The closed set of Hub settings the `settings` table persists.
//!
//! Both storage backends refuse any other key on write and skip it on load, so
//! retired product settings (for example `session.autoResume.default`) stay
//! ignored. Every `Hub::set_setting` caller must use a key registered here;
//! `examples()` drives the backend round-trip tests.

pub const REGISTRATION_SETTING: &str = "cowboy.registration";
pub const PERMISSIONS_SETTING: &str = "cowboy.permissions";
pub const SESSION_LIMITS_SETTING: &str = "cowboy.session_limits";
pub const ADMIN_IDENTITIES_SETTING: &str = "cowboy.admin.identities";

/// Admin keys persist like every other key here but on the Hub never appear on product `/ws`.
#[must_use]
pub fn is_admin_setting_key(key: &str) -> bool {
    matches!(
        key,
        REGISTRATION_SETTING
            | PERMISSIONS_SETTING
            | SESSION_LIMITS_SETTING
            | ADMIN_IDENTITIES_SETTING
    )
}

/// When this database first ran a Controller that writes Call transcript
/// anchors (docs/background-tasks.md). Older calls are not anchored.
pub const TRANSCRIPT_ANCHORS_CALLS_SINCE: &str = "transcript_anchors.calls_since_admission";
/// `<domain>` -> what the owner was told about its missing store, or null. One short row
/// each for the holds and the Machines.
pub const UNAVAILABLE_DOMAIN_PREFIX: &str = "unavailable_domain:";
/// Session id -> first epoch ms a retention pass saw the session dormant.
pub const SESSION_DORMANT_SINCE: &str = "session_dormant_since";
/// `<machine>:<provider>:<digest>` -> epoch ms an unattended update to that
/// release last crashed a session. Survives a Controller restart; one short
/// row per failed release, so it needs no pruning.
pub const PROVIDER_UPDATE_FAILURE_PREFIX: &str = "provider_update_failure:";
/// One timestamp for the current deliberate Trash entry, or null.
pub const PERSON_TRASH_PREFIX: &str = "person_trash:";
/// The same mark for a session; its id follows.
pub const PERSON_TRASH_SESSION_PREFIX: &str = "person_trash:session:";
/// UI-owned per-Machine maintenance policy; TOML supplies inherited defaults.
pub const MACHINE_MAINTENANCE_PREFIX: &str = "machine_maintenance:";
/// A never-dispatched prompt waiting for resources, resumable after restart.
pub const SESSION_RESOURCE_WAIT_PREFIX: &str = "session_resource_wait:";
/// Held Send now command ids whose intent ended, each with when
/// (`[{"cmid", "at_ms"}]`, kept for the replay window), so a client replaying
/// one after a reconnect sends nothing; the session id follows.
pub const SESSION_HELD_SENDS_PREFIX: &str = "session_held_sends:";
/// Somebody asked to stop the running turn, and its end is not reported yet: a
/// restart meanwhile did not cut the turn off. The session id follows.
pub const SESSION_STOP_ASKED_PREFIX: &str = "session_stop_asked:";
/// Drafts that move to or from another session as soon as this one is back from
/// its actor. The session id follows.
pub const SESSION_WAITING_MOVES_PREFIX: &str = "session_waiting_moves:";
/// The session is to be deleted for good as soon as it is back from its actor.
/// The session id follows.
pub const SESSION_WAITING_DELETION_PREFIX: &str = "session_waiting_deletion:";
/// Explicit queue pause must survive a Controller restart.
pub const SESSION_QUEUE_PAUSED_PREFIX: &str = "session_queue_paused:";
/// Why only a person may end that pause or send past it. Any value that is not null
/// says so, also one that this release does not know. The session id follows.
pub const SESSION_PAUSE_REASON_PREFIX: &str = "session_pause_reason:";
/// Durable hibernation marker surviving Clear and Controller restarts; the session id follows.
pub const SESSION_HIBERNATED_PREFIX: &str = "session_hibernated:";
/// Revision of a staged `NextAgent` authored by an interactive Person (paid keepalive consent).
pub const SESSION_CONTEXT_PAID_CONSENT_PREFIX: &str = "session_context_paid_consent:";
pub const SESSION_DELIVERY_POLICY_PREFIX: &str = "session_delivery_policy:";
/// A session's native-first capability override; the session id follows.
pub const SESSION_CAPABILITIES_PREFIX: &str = "session_capabilities:";
/// Per-session preference for Sol delegation.
pub const SESSION_SOL_DELEGATION_PREFIX: &str = "session_sol_delegation:";
/// Per-session delivery record for the delegation guidance.
pub const SESSION_SOL_DELEGATION_DELIVERY_PREFIX: &str = "session_sol_delegation_delivery:";
/// Per-session delegation refusal history.
pub const SESSION_SOL_DELEGATION_REFUSALS_PREFIX: &str = "session_sol_delegation_refusals:";
pub const SESSION_DELIVERY_HOLD_PREFIX: &str = "session_delivery_hold:";
/// Active/uncertain steer reservations protecting source queue/draft rows across restarts.
pub const SESSION_STEER_RESERVATIONS_PREFIX: &str = "session_steer_reservations:";
/// The uncertain-effect sequence the owner acknowledged; the session id follows.
pub const SESSION_UNCERTAIN_EFFECT_ACK_PREFIX: &str = "session_uncertain_effect_ack:";
/// The kill switch's native logout of one named-only account; the account id follows.
pub const PROVIDER_ACCOUNT_LOGOUT_PREFIX: &str = "provider_account_logout:";
pub const SESSION_CONTEXT_PREFIX: &str = "session_context:";
/// The prompt that carries a session's linked context; the session id follows.
pub const SESSION_CONTEXT_CARRIER_PREFIX: &str = "session_context_carrier:";
/// The session a continuation was created from; the destination id follows.
/// Retained on purge: an ID-only link can connect surviving continuations
/// through a deleted intermediate (like the retained lineage edges).
pub const SESSION_CONTINUED_FROM_PREFIX: &str = "session_continued_from:";
/// A handed-off source the user chose to keep working in; the source id follows.
pub const SESSION_HANDOFF_RESUMED_PREFIX: &str = "session_handoff_resumed:";
/// A fork's source and pending native fork; the destination id follows.
pub const SESSION_FORK_PREFIX: &str = "session_fork:";
/// Native session ids that Clear conversation discarded (a bounded array);
/// runtime frames still reporting one are fenced. The session id follows.
pub const SESSION_CLEARED_NATIVE_PREFIX: &str = "session_cleared_native:";
/// Worker epochs a user Clear discarded (a bounded array), written in the
/// Clear's transaction; the managed-call gateway never authorizes or issues
/// a grant to one again, across Controller restarts. The session id follows.
pub const SESSION_CLEARED_WORKER_PREFIX: &str = "session_cleared_worker:";
/// The session whose agent spawned this one through the Agent API and had it
/// filed beside it; the spawned id follows. Orders later spawns after it.
pub const SESSION_SPAWNED_FROM_PREFIX: &str = "session_spawned_from:";
/// The session whose agent created this one through the Agent API, wherever
/// it was filed; the created id follows. Its messages may start call-budget
/// turns (docs/managed-agent-calls.md#call-budgets).
pub const SESSION_CREATED_BY_PREFIX: &str = "session_created_by:";
/// The task brief metadata of a delegated executor, keyed by the child session.
pub const DELEGATION_TASK_PREFIX: &str = "delegation_task:";
/// Owner's presentation-only sidebar detach preference; the session id follows.
pub const SESSION_SIDEBAR_DETACHED_PREFIX: &str = "session_sidebar_detached:";
/// Explicit cascade Trash membership for a trashed ordinary descendant; the
/// child id follows. The value names its root and Trash epoch.
pub const SESSION_TRASHED_WITH_PREFIX: &str = "session_trashed_with:";
/// Only one side had this session in the Trash after a restore from backups, so
/// nothing deletes it; its id follows. The value names the Trash epoch.
pub const SESSION_TRASH_KEPT_PREFIX: &str = "session_trash_kept:";
/// Exclusive event sequence through which a failed launch observed no turn.
pub const SESSION_STARTUP_HISTORY_PREFIX: &str = "session_startup_history:";
/// Initial peer failure notice to check before retiring an unused child.
pub const SESSION_STARTUP_CLEANUP_PREFIX: &str = "session_startup_cleanup:";
/// The creator's messages that started call-budget turns in this session,
/// newest last; the session id follows.
pub const SESSION_TURN_GRANTS_PREFIX: &str = "session_turn_grants:";
/// The newest event sequence when a transcript was cleared while the
/// session's owner turn was not known; the session id follows. Its call budget
/// refuses until a newer owner prompt or grant names a turn.
pub const SESSION_OWNER_TURN_LOST_PREFIX: &str = "session_owner_turn_lost:";
/// Per-session opt-in for idle Provider updates; the session id follows.
pub const SESSION_PROVIDER_AUTO_UPDATE_PREFIX: &str = "session_provider_auto_update:";
/// Per-session context renewal override (bool); the session id follows.
pub const SESSION_CONTEXT_ROLLOVER_PREFIX: &str = "session_context_rollover:";
/// Agent tools defaults for one agent kind; the agent id follows.
pub const AGENT_TOOLS_PREFIX: &str = "agent_tools:";
/// A session's agent tools override; the session id follows.
pub const SESSION_TOOLS_PREFIX: &str = "session_tools:";
/// Routine review effort for one agent kind, kept outside the schema-one
/// Tools document so older readers never see it; the agent id follows.
pub const AGENT_REVIEW_EFFORT_PREFIX: &str = "agent_review_effort:";
/// A session's routine review effort override; the session id follows.
pub const SESSION_REVIEW_EFFORT_PREFIX: &str = "session_review_effort:";
/// The calls-per-owner-turn limit of one agent kind, kept beside the
/// schema-one Tools document (which keeps its legacy `max_per_session` for a
/// predecessor Controller); the agent id follows.
pub const AGENT_TURN_BUDGET_PREFIX: &str = "agent_turn_budget:";
/// A session's calls-per-owner-turn override, kept beside its schema-one
/// Tools override so a predecessor Controller still parses that document;
/// the session id follows.
pub const SESSION_TURN_BUDGET_PREFIX: &str = "session_turn_budget:";
/// Explicit MCP selections are session-owned; cloning a session grants none.
pub const SESSION_MCP_BINDINGS_PREFIX: &str = "session_mcp_bindings:";
/// The directory MCP default resolved at creation and its visible outcome.
pub const SESSION_MCP_DEFAULT_PREFIX: &str = "session_mcp_default:";
/// Values an in-place agent change replaced, restorable until the next send;
/// the session id follows.
pub const SESSION_CONFIG_REVERT_PREFIX: &str = "session_config_revert:";
/// One-shot request to adopt the installed Provider release once the session
/// is idle; the session id follows.
pub const SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX: &str = "session_provider_update_when_idle:";
/// Durable pre-reload release pin recorded before a cross-release Provider
/// reload commits so a cancelled or crash-interrupted reload can safely roll
/// back to the surviving worker; the session id follows.
pub const SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX: &str = "session_provider_reload_rollback:";
/// A successful credential reload for a particular failure sequence and credential generation.
pub const SESSION_PROVIDER_AUTH_RECOVERY_PREFIX: &str = "session_provider_auth_recovery:";
/// Product-neutral external Trigger run metadata; the session id follows.
pub const SESSION_TRIGGER_PREFIX: &str = "session_trigger:";
/// Deferred `call-notice:` undelivered receipts awaiting durable
/// `dispatch_worker_epoch` proof so receipts survive worker exit and restart.
pub const SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX: &str = "session_pending_undelivered_notices:";
/// Parent session ID of a durable Tier B subagent child; the child id follows.
pub const SESSION_SUBAGENT_PARENT_PREFIX: &str = "session_subagent_parent:";
/// Trusted launch policy JSON of a durable Tier B subagent child; the child id follows.
pub const SESSION_SUBAGENT_POLICY_PREFIX: &str = "session_subagent_policy:";
/// Immutable worker identity JSON of a Stage 3 Swarm worker; the worker session id follows.
pub const SESSION_SWARM_IDENTITY_PREFIX: &str = "session_swarm_identity:";
/// Trusted launch policy JSON of a Stage 3 Swarm worker; the worker session id follows.
pub const SESSION_SWARM_POLICY_PREFIX: &str = "session_swarm_policy:";
/// Immutable identity JSON of a Stage 4 Workflow child agent; the child session id follows.
pub const SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX: &str = "session_workflow_agent_identity:";
/// Trusted launch policy JSON of a Stage 4 Workflow child agent; the child session id follows.
pub const SESSION_WORKFLOW_AGENT_POLICY_PREFIX: &str = "session_workflow_agent_policy:";
/// Durable failure/refusal hold surviving repeated clean-exit snapshots and
/// Controller restarts; cleared only when a new attempt starts (`Starting`/`Busy`).
pub const SESSION_FAILURE_HOLD_PREFIX: &str = "session_failure_hold:";
/// The one automatic start a failed session had since its owner last acted;
/// the session id follows. An older Controller ignores it.
pub const SESSION_AUTOMATIC_RESTART_PREFIX: &str = "session_timer_restart:";
/// Message ids of prompts a client cancelled while they were on their way to
/// the worker; the session id follows. An older Controller ignores it.
pub const SESSION_CANCELLED_PROMPTS_PREFIX: &str = "session_cancelled_prompts:";
/// Message ids of queued prompts that the person removed (a bounded array), so
/// that a repeated send does not queue one again. The session id follows.
pub const SESSION_REMOVED_PROMPTS_PREFIX: &str = "session_removed_prompts:";
/// Controller-owned in-flight prompts awaiting worker confirmation or salvage;
/// the session id follows.
pub const SESSION_IN_FLIGHT_PROMPTS_PREFIX: &str = "session_in_flight_prompts:";
/// Workers whose output waits at the Machine, each with an event that was left
/// there; the session id follows. An older Controller ignores it.
pub const SESSION_OUTPUT_PAUSE_PREFIX: &str = "session_output_pause:";

/// If `key` is a per-session Hub setting (`session_<kind>:<session_id>`),
/// return the owning session id.
#[must_use]
pub fn session_setting_id(key: &str) -> Option<&str> {
    SESSION_STATE_PREFIXES
        .iter()
        .copied()
        .chain([
            SESSION_CONTINUED_FROM_PREFIX,
            SESSION_PROVIDER_AUTO_UPDATE_PREFIX,
            SESSION_CONTEXT_ROLLOVER_PREFIX,
            SESSION_TOOLS_PREFIX,
            SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX,
        ])
        .find_map(|prefix| key.strip_prefix(prefix).filter(|rest| !rest.is_empty()))
}

/// Settings tombstoned when their session is removed.
pub const SESSION_STATE_PREFIXES: &[&str] = &[
    SESSION_RESOURCE_WAIT_PREFIX,
    SESSION_HELD_SENDS_PREFIX,
    SESSION_QUEUE_PAUSED_PREFIX,
    SESSION_PAUSE_REASON_PREFIX,
    SESSION_HIBERNATED_PREFIX,
    SESSION_CONTEXT_PAID_CONSENT_PREFIX,
    SESSION_DELIVERY_POLICY_PREFIX,
    SESSION_CAPABILITIES_PREFIX,
    SESSION_SOL_DELEGATION_PREFIX,
    SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
    SESSION_SOL_DELEGATION_REFUSALS_PREFIX,
    SESSION_DELIVERY_HOLD_PREFIX,
    SESSION_STEER_RESERVATIONS_PREFIX,
    SESSION_UNCERTAIN_EFFECT_ACK_PREFIX,
    SESSION_CONTEXT_PREFIX,
    SESSION_CONTEXT_CARRIER_PREFIX,
    SESSION_HANDOFF_RESUMED_PREFIX,
    SESSION_FORK_PREFIX,
    SESSION_CLEARED_NATIVE_PREFIX,
    SESSION_CLEARED_WORKER_PREFIX,
    SESSION_SPAWNED_FROM_PREFIX,
    SESSION_CREATED_BY_PREFIX,
    DELEGATION_TASK_PREFIX,
    SESSION_SIDEBAR_DETACHED_PREFIX,
    SESSION_TRASHED_WITH_PREFIX,
    SESSION_TRASH_KEPT_PREFIX,
    SESSION_STARTUP_HISTORY_PREFIX,
    SESSION_STARTUP_CLEANUP_PREFIX,
    SESSION_TURN_GRANTS_PREFIX,
    SESSION_OWNER_TURN_LOST_PREFIX,
    SESSION_CONFIG_REVERT_PREFIX,
    SESSION_MCP_BINDINGS_PREFIX,
    SESSION_MCP_DEFAULT_PREFIX,
    SESSION_REVIEW_EFFORT_PREFIX,
    SESSION_TURN_BUDGET_PREFIX,
    SESSION_TRIGGER_PREFIX,
    SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
    SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
    SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
    SESSION_SUBAGENT_PARENT_PREFIX,
    SESSION_SUBAGENT_POLICY_PREFIX,
    SESSION_SWARM_IDENTITY_PREFIX,
    SESSION_SWARM_POLICY_PREFIX,
    SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
    SESSION_WORKFLOW_AGENT_POLICY_PREFIX,
    SESSION_FAILURE_HOLD_PREFIX,
    SESSION_STOP_ASKED_PREFIX,
    SESSION_WAITING_MOVES_PREFIX,
    SESSION_WAITING_DELETION_PREFIX,
    SESSION_AUTOMATIC_RESTART_PREFIX,
    SESSION_CANCELLED_PROMPTS_PREFIX,
    SESSION_REMOVED_PROMPTS_PREFIX,
    SESSION_IN_FLIGHT_PROMPTS_PREFIX,
    SESSION_OUTPUT_PAUSE_PREFIX,
];

#[must_use]
pub fn is_persisted_setting_key(key: &str) -> bool {
    is_admin_setting_key(key)
        || key == SESSION_DORMANT_SINCE
        || key == TRANSCRIPT_ANCHORS_CALLS_SINCE
        || [
            UNAVAILABLE_DOMAIN_PREFIX,
            PROVIDER_UPDATE_FAILURE_PREFIX,
            PROVIDER_ACCOUNT_LOGOUT_PREFIX,
            MACHINE_MAINTENANCE_PREFIX,
            PERSON_TRASH_PREFIX,
            SESSION_RESOURCE_WAIT_PREFIX,
            SESSION_HELD_SENDS_PREFIX,
            SESSION_QUEUE_PAUSED_PREFIX,
            SESSION_PAUSE_REASON_PREFIX,
            SESSION_HIBERNATED_PREFIX,
            SESSION_CONTEXT_PAID_CONSENT_PREFIX,
            SESSION_DELIVERY_POLICY_PREFIX,
            SESSION_CAPABILITIES_PREFIX,
            SESSION_SOL_DELEGATION_PREFIX,
            SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
            SESSION_SOL_DELEGATION_REFUSALS_PREFIX,
            SESSION_DELIVERY_HOLD_PREFIX,
            SESSION_STEER_RESERVATIONS_PREFIX,
            SESSION_UNCERTAIN_EFFECT_ACK_PREFIX,
            SESSION_CONTEXT_PREFIX,
            SESSION_CONTEXT_CARRIER_PREFIX,
            SESSION_CONTINUED_FROM_PREFIX,
            SESSION_HANDOFF_RESUMED_PREFIX,
            SESSION_FORK_PREFIX,
            SESSION_CLEARED_NATIVE_PREFIX,
            SESSION_CLEARED_WORKER_PREFIX,
            SESSION_SPAWNED_FROM_PREFIX,
            SESSION_CREATED_BY_PREFIX,
            DELEGATION_TASK_PREFIX,
            SESSION_SIDEBAR_DETACHED_PREFIX,
            SESSION_TRASHED_WITH_PREFIX,
            SESSION_TRASH_KEPT_PREFIX,
            SESSION_STARTUP_HISTORY_PREFIX,
            SESSION_STARTUP_CLEANUP_PREFIX,
            SESSION_TURN_GRANTS_PREFIX,
            SESSION_OWNER_TURN_LOST_PREFIX,
            SESSION_PROVIDER_AUTO_UPDATE_PREFIX,
            SESSION_CONTEXT_ROLLOVER_PREFIX,
            AGENT_TOOLS_PREFIX,
            SESSION_TOOLS_PREFIX,
            AGENT_REVIEW_EFFORT_PREFIX,
            SESSION_REVIEW_EFFORT_PREFIX,
            AGENT_TURN_BUDGET_PREFIX,
            SESSION_TURN_BUDGET_PREFIX,
            SESSION_MCP_BINDINGS_PREFIX,
            SESSION_MCP_DEFAULT_PREFIX,
            SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX,
            SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
            SESSION_CONFIG_REVERT_PREFIX,
            SESSION_TRIGGER_PREFIX,
            SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX,
            SESSION_SUBAGENT_PARENT_PREFIX,
            SESSION_SUBAGENT_POLICY_PREFIX,
            SESSION_SWARM_IDENTITY_PREFIX,
            SESSION_SWARM_POLICY_PREFIX,
            SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX,
            SESSION_WORKFLOW_AGENT_POLICY_PREFIX,
            SESSION_FAILURE_HOLD_PREFIX,
            SESSION_STOP_ASKED_PREFIX,
            SESSION_WAITING_MOVES_PREFIX,
            SESSION_WAITING_DELETION_PREFIX,
            SESSION_AUTOMATIC_RESTART_PREFIX,
            SESSION_CANCELLED_PROMPTS_PREFIX,
            SESSION_REMOVED_PROMPTS_PREFIX,
            SESSION_IN_FLIGHT_PROMPTS_PREFIX,
            SESSION_OUTPUT_PAUSE_PREFIX,
        ]
        .into_iter()
        .any(|prefix| {
            key.strip_prefix(prefix)
                .is_some_and(|rest| !rest.is_empty())
        })
}

/// One concrete key per registered setting.
#[cfg(any(test, feature = "test-support"))]
pub fn examples() -> Vec<String> {
    vec![
        REGISTRATION_SETTING.to_owned(),
        PERMISSIONS_SETTING.to_owned(),
        SESSION_LIMITS_SETTING.to_owned(),
        ADMIN_IDENTITIES_SETTING.to_owned(),
        SESSION_DORMANT_SINCE.to_owned(),
        TRANSCRIPT_ANCHORS_CALLS_SINCE.to_owned(),
        format!("{UNAVAILABLE_DOMAIN_PREFIX}holds"),
        format!("{PERSON_TRASH_SESSION_PREFIX}sess-1"),
        format!("{MACHINE_MAINTENANCE_PREFIX}ovh"),
        format!("{PROVIDER_ACCOUNT_LOGOUT_PREFIX}11111111-1111-4111-8111-111111111111"),
        format!("{SESSION_RESOURCE_WAIT_PREFIX}sess-1"),
        format!("{SESSION_HELD_SENDS_PREFIX}sess-1"),
        format!("{SESSION_QUEUE_PAUSED_PREFIX}sess-1"),
        format!("{SESSION_PAUSE_REASON_PREFIX}sess-1"),
        format!("{SESSION_DELIVERY_POLICY_PREFIX}sess-1"),
        format!("{SESSION_CAPABILITIES_PREFIX}sess-1"),
        format!("{SESSION_SOL_DELEGATION_PREFIX}sess-1"),
        format!("{SESSION_SOL_DELEGATION_DELIVERY_PREFIX}sess-1"),
        format!("{SESSION_SOL_DELEGATION_REFUSALS_PREFIX}sess-1"),
        format!("{SESSION_DELIVERY_HOLD_PREFIX}sess-1"),
        format!("{SESSION_STEER_RESERVATIONS_PREFIX}sess-1"),
        format!("{SESSION_UNCERTAIN_EFFECT_ACK_PREFIX}sess-1"),
        format!("{SESSION_CONTEXT_PREFIX}sess-1"),
        format!("{SESSION_CONTEXT_CARRIER_PREFIX}sess-1"),
        format!("{SESSION_CONTINUED_FROM_PREFIX}sess-1"),
        format!("{SESSION_HANDOFF_RESUMED_PREFIX}sess-1"),
        format!("{SESSION_FORK_PREFIX}sess-1"),
        format!("{SESSION_CLEARED_NATIVE_PREFIX}sess-1"),
        format!("{SESSION_CLEARED_WORKER_PREFIX}sess-1"),
        format!("{SESSION_SPAWNED_FROM_PREFIX}sess-1"),
        format!("{SESSION_CREATED_BY_PREFIX}sess-1"),
        format!("{DELEGATION_TASK_PREFIX}sess-1"),
        format!("{SESSION_SIDEBAR_DETACHED_PREFIX}sess-1"),
        format!("{SESSION_TRASHED_WITH_PREFIX}sess-1"),
        format!("{SESSION_TRASH_KEPT_PREFIX}sess-1"),
        format!("{SESSION_STARTUP_HISTORY_PREFIX}sess-1"),
        format!("{SESSION_STARTUP_CLEANUP_PREFIX}sess-1"),
        format!("{SESSION_TURN_GRANTS_PREFIX}sess-1"),
        format!("{SESSION_OWNER_TURN_LOST_PREFIX}sess-1"),
        format!("{SESSION_PROVIDER_AUTO_UPDATE_PREFIX}sess-1"),
        format!("{SESSION_CONTEXT_ROLLOVER_PREFIX}sess-1"),
        format!("{AGENT_TOOLS_PREFIX}codex"),
        format!("{SESSION_TOOLS_PREFIX}sess-1"),
        format!("{AGENT_REVIEW_EFFORT_PREFIX}codex"),
        format!("{SESSION_REVIEW_EFFORT_PREFIX}sess-1"),
        format!("{AGENT_TURN_BUDGET_PREFIX}codex"),
        format!("{SESSION_TURN_BUDGET_PREFIX}sess-1"),
        format!("{SESSION_MCP_BINDINGS_PREFIX}sess-1"),
        format!("{SESSION_MCP_DEFAULT_PREFIX}sess-1"),
        format!("{SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX}sess-1"),
        format!("{SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX}sess-1"),
        format!("{SESSION_PROVIDER_AUTH_RECOVERY_PREFIX}sess-1"),
        format!("{SESSION_CONFIG_REVERT_PREFIX}sess-1"),
        format!("{SESSION_TRIGGER_PREFIX}sess-1"),
        format!("{SESSION_PENDING_UNDELIVERED_NOTICES_PREFIX}sess-1"),
        format!("{SESSION_SUBAGENT_PARENT_PREFIX}sess-1"),
        format!("{SESSION_SUBAGENT_POLICY_PREFIX}sess-1"),
        format!("{SESSION_SWARM_IDENTITY_PREFIX}sess-1"),
        format!("{SESSION_SWARM_POLICY_PREFIX}sess-1"),
        format!("{SESSION_WORKFLOW_AGENT_IDENTITY_PREFIX}sess-1"),
        format!("{SESSION_WORKFLOW_AGENT_POLICY_PREFIX}sess-1"),
        format!("{SESSION_FAILURE_HOLD_PREFIX}sess-1"),
        format!("{SESSION_STOP_ASKED_PREFIX}sess-1"),
        format!("{SESSION_WAITING_MOVES_PREFIX}sess-1"),
        format!("{SESSION_WAITING_DELETION_PREFIX}sess-1"),
        format!("{SESSION_AUTOMATIC_RESTART_PREFIX}sess-1"),
        format!("{SESSION_CANCELLED_PROMPTS_PREFIX}sess-1"),
        format!("{SESSION_REMOVED_PROMPTS_PREFIX}sess-1"),
        format!("{SESSION_IN_FLIGHT_PROMPTS_PREFIX}sess-1"),
        format!("{SESSION_OUTPUT_PAUSE_PREFIX}sess-1"),
    ]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn registry_accepts_every_example_and_nothing_retired() {
        for key in examples() {
            assert!(is_persisted_setting_key(&key), "{key}");
        }
        for key in [
            "session.autoResume.default",
            "unrelated",
            SESSION_SPAWNED_FROM_PREFIX,
            SESSION_CREATED_BY_PREFIX,
            DELEGATION_TASK_PREFIX,
            SESSION_SIDEBAR_DETACHED_PREFIX,
            SESSION_TRASHED_WITH_PREFIX,
            SESSION_TRASH_KEPT_PREFIX,
            SESSION_STARTUP_HISTORY_PREFIX,
            SESSION_STARTUP_CLEANUP_PREFIX,
            SESSION_TURN_GRANTS_PREFIX,
            SESSION_OWNER_TURN_LOST_PREFIX,
            SESSION_PROVIDER_AUTO_UPDATE_PREFIX,
            AGENT_TOOLS_PREFIX,
            SESSION_TOOLS_PREFIX,
            AGENT_REVIEW_EFFORT_PREFIX,
            SESSION_REVIEW_EFFORT_PREFIX,
            AGENT_TURN_BUDGET_PREFIX,
            SESSION_TURN_BUDGET_PREFIX,
            SESSION_MCP_BINDINGS_PREFIX,
            SESSION_MCP_DEFAULT_PREFIX,
            SESSION_PROVIDER_UPDATE_WHEN_IDLE_PREFIX,
            SESSION_PROVIDER_RELOAD_ROLLBACK_PREFIX,
            SESSION_PROVIDER_AUTH_RECOVERY_PREFIX,
            SESSION_CONFIG_REVERT_PREFIX,
            SESSION_STEER_RESERVATIONS_PREFIX,
            SESSION_CAPABILITIES_PREFIX,
            SESSION_SOL_DELEGATION_PREFIX,
            SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
            SESSION_SOL_DELEGATION_REFUSALS_PREFIX,
            SESSION_TRIGGER_PREFIX,
            SESSION_FAILURE_HOLD_PREFIX,
            SESSION_STOP_ASKED_PREFIX,
            SESSION_WAITING_MOVES_PREFIX,
            SESSION_WAITING_DELETION_PREFIX,
            SESSION_AUTOMATIC_RESTART_PREFIX,
            SESSION_CANCELLED_PROMPTS_PREFIX,
            SESSION_REMOVED_PROMPTS_PREFIX,
            SESSION_IN_FLIGHT_PROMPTS_PREFIX,
            SESSION_OUTPUT_PAUSE_PREFIX,
        ] {
            assert!(!is_persisted_setting_key(key), "{key}");
        }
    }

    #[test]
    fn sol_delegation_settings_are_session_owned() {
        for prefix in [
            SESSION_SOL_DELEGATION_PREFIX,
            SESSION_SOL_DELEGATION_DELIVERY_PREFIX,
            SESSION_SOL_DELEGATION_REFUSALS_PREFIX,
        ] {
            let key = format!("{prefix}sess-1");
            assert!(examples().contains(&key));
            assert!(is_persisted_setting_key(&key));
            assert_eq!(session_setting_id(&key), Some("sess-1"));
            assert!(SESSION_STATE_PREFIXES.contains(&prefix));
            assert_eq!(session_setting_id(prefix), None);
        }
    }

    #[test]
    fn capability_exposure_setting_is_session_owned() {
        let key = format!("{SESSION_CAPABILITIES_PREFIX}sess-1");
        assert!(is_persisted_setting_key(&key));
        assert_eq!(session_setting_id(&key), Some("sess-1"));
        assert!(SESSION_STATE_PREFIXES.contains(&SESSION_CAPABILITIES_PREFIX));
    }

    #[test]
    fn sidebar_detach_setting_is_session_owned() {
        let key = format!("{SESSION_SIDEBAR_DETACHED_PREFIX}sess-1");
        assert!(examples().contains(&key));
        assert!(is_persisted_setting_key(&key));
        assert_eq!(session_setting_id(&key), Some("sess-1"));
        assert!(SESSION_STATE_PREFIXES.contains(&SESSION_SIDEBAR_DETACHED_PREFIX));
        assert_eq!(session_setting_id(SESSION_SIDEBAR_DETACHED_PREFIX), None);
    }
}
