use super::Store;
use crate::store::{fixtures::TestPool, observed_sql as sql};
use anyhow::{Context as _, Result};
use sqlx::{
    Connection as _,
    sqlite::{SqliteConnectOptions, SqliteConnection},
};
use std::{collections::BTreeSet, path::Path};
const TABLES: &[&str] = &[
    "provider_account_registries",
    "provider_account_operations",
    "provider_account_stops",
    "provider_account_agent_stops",
    "provider_account_controls",
    "provider_account_fences",
    "provider_account_restores",
    "provider_account_unobserved_files",
    "provider_account_grants",
    "provider_grant_routes",
    "provider_login_operations",
    "provider_native_generations",
    "provider_native_login_renewals",
    "browser_placements",
    "provider_legacy_browsers",
    "provider_browser_shares",
    "provider_browser_share_members",
    "provider_browser_share_bindings",
    "standalone_browsers",
    "standalone_browser_operations",
    "browser_pending_navigations",
    "provider_session_transitions",
    "provider_session_transition_stops",
    "provider_session_transition_commits",
    "agent_api_operations",
    "user_preference_owners",
    "user_preferences",
    "user_preference_operations",
    "draft_document_owners",
    "draft_documents",
    "draft_workspace_folder_imports",
    "workspace_item_order",
    "draft_document_operations",
    "draft_document_history",
    "draft_document_trash_meta",
    "draft_document_tombstones",
    "draft_document_purged_ops",
    "folder_trash_only_receipts",
    "library_moved",
    "core_security_authority",
    "cardea_operation_capacity",
    "cardea_operations",
    "cardea_v4_intents",
    "cardea_v4_logins",
    "cardea_v4_proofs",
    "machines",
    "serialized_account_requirements",
    "usage_execution_machines",
    "plugin_install_operations",
    "plugin_install_staging_resolutions",
    "plugin_uninstall_operations",
    "plugin_uninstall_resolutions",
    "telemetry_binding_journal",
    "users",
    "user_devices",
    "user_device_refresh_tokens",
    "active_client_leases",
    "capacity_waiters",
    "oidc_logout_jtis",
    "auth_audit_events",
    "external_passkey_ceremonies",
    "session_folders",
    "sessions",
    "session_births",
    "session_purges",
    "session_agents",
    "session_reservations",
    "session_draft_transfers",
    "session_work_leases",
    "session_agent_segments",
    "session_agent_advances",
    "session_active_spec",
    "session_doc_snapshots",
    "session_pinned_docs",
    "doc_translation_cache",
    "experiments",
    "experiment_revisions",
    "experiment_proposals",
    "session_experiment_assignments",
    "experiment_mcp_call_facts",
    "experiment_decision_snapshots",
    "experiment_audit_log",
    "prompt_dispatches",
    "managed_agent_calls",
    "route_receipts",
    "session_mutation_receipts",
    "managed_call_notices",
    "peer_watches",
    "managed_call_approval_revisions",
    "managed_call_approvals",
    "approval_notices",
    "peer_notices",
    "background_commands",
    "background_command_notices",
    "subagent_definitions",
    "subagent_sessions",
    "subagent_turns",
    "subagent_notices",
    "swarms",
    "swarm_members",
    "swarm_read_cursors",
    "swarm_messages",
    "swarm_tasks",
    "swarm_notices",
    "swarm_operations",
    "workflows",
    "workflow_events",
    "workflow_agents",
    "workflow_rpc_receipts",
    "workflow_notices",
    "session_worker_task_observations",
    "managed_review_inputs",
    "managed_review_sources",
    "events",
    "archived_lineage_segments",
    "archived_lineage_events",
    "session_lineage_edges",
    "session_turn_completions",
    "session_duplicate_receipts",
    "worktree_deletions",
    "turn_cache_facts",
    "session_cache_events",
    "turn_cache_backfill_state",
    "transcript_anchors",
    "subagent_events",
    "session_native_conversations",
    "native_conversation_purges",
    "session_widgets",
    "session_widget_interactions",
    "session_widget_html_versions",
    "session_widget_clears",
    "session_widget_html_stages",
    "session_widget_html_stage_chunks",
    "session_widget_html_stage_begins",
    "notification_intents",
    "notification_deliveries",
    "web_push_subscriptions",
    "task_acknowledgements",
    "settings",
    "scheduled_wakeups",
    "scheduled_provider_actions",
    "provider_account_reset_schedules",
    "provider_action_logs",
    "machine_enrollment_tokens",
    "runtime_incidents",
    "provider_usage_events",
    "provider_usage_producers",
    "user_sessions",
    "browser_device_bindings",
    "user_api_tokens",
    "user_passkeys",
    "admin_passkeys",
    "automations",
    "automation_revisions",
    "account_metadata",
    "identities",
    "entitlements",
    "quota_pools",
    "identity_links",
    "identity_link_operations",
    "quota_observation_pools",
    "provider_accounts",
    "agents",
    "agent_revisions",
    "skills",
    "agent_skills",
    "mcp_servers",
    "agent_mcp_servers",
    "policy_profiles",
    "agent_policy_profiles",
    "session_policy_intents",
    "routes",
    "providers",
    "models",
    "offerings",
    "agent_offering_shortlists",
    "pi_dispatch_reservations",
    "specialized_tool_grants",
    "specialized_tool_holds",
    "custom_endpoints",
    "passive_spend_ledger",
    "agent_replacements",
    "binding_snapshots",
    "automation_revision_bindings",
    "automation_runs",
    "automation_run_descendants",
    "automation_capacity_locks",
    "automation_machine_fences",
    "automation_approval_challenges",
    "automation_operation_receipts",
    "automation_notification_intents",
    "automation_notification_deliveries",
    "web_push_subscription_capabilities",
    "automation_notification_prefs",
    "portolan_approvals",
    "portolan_audit",
    "portolan_outbox",
    "portolan_watermark",
    "p10_admission_freezes",
    "p10_admission_records",
    "p10_reservation_ledger",
    "p10_account_grants",
    "p10_management_profiles",
    "p10_profile_bindings",
];

/// The main database keeps these tables as well. Their rows are copied there, and
/// the first start takes them over.
const ALSO_IN_MAIN: [&str; 3] = [
    "session_cache_events",
    "turn_cache_facts",
    "experiment_mcp_call_facts",
];
const EVAL_LEDGER_TABLES: &[&str] = &[
    "eval_facts",
    "eval_digests",
    "eval_projector_state",
    "eval_session_cursors",
    "eval_rollups_hourly",
    "eval_rollups_daily",
    "eval_rollup_dirty",
    "eval_rollups_session_daily",
    "eval_session_rollup_days",
    "eval_session_rollup_dirty",
    "eval_fact_sessions",
    "eval_user_text_keys",
    "eval_meta",
    "eval_account_windows",
];
async fn sqlite_tables(destination: &mut SqliteConnection) -> Result<BTreeSet<String>> {
    let rows: Vec<String> = sql::query_scalar(
        r"SELECT name
          FROM sqlite_schema
          WHERE type = 'table'
            AND name NOT LIKE 'sqlite_%'
            AND name <> '_sqlx_migrations'
          ORDER BY name",
    )
    .fetch_all(destination)
    .await
    .context("listing SQLite Cowboy tables")?;
    Ok(rows.into_iter().collect())
}
fn require_tables(
    actual: &BTreeSet<String>,
    expected: impl IntoIterator<Item = &'static str>,
    backend: &str,
) -> Result<()> {
    let expected: BTreeSet<String> = expected.into_iter().map(str::to_owned).collect();
    anyhow::ensure!(
        actual == &expected,
        "{backend} table set does not match the copy contract: expected {expected:?}, found {actual:?}"
    );
    Ok(())
}

async fn copy_schema_contract(store: &Store, evals_file: &Path) {
    let all: BTreeSet<_> = TABLES.iter().chain(EVAL_LEDGER_TABLES).copied().collect();
    assert_eq!(
        all.len(),
        TABLES.len() + EVAL_LEDGER_TABLES.len(),
        "copy order contains duplicate tables"
    );
    let TestPool::Sqlite(pool) = store.test_pool();
    let mut main = pool.acquire().await.unwrap();
    require_tables(
        &sqlite_tables(&mut main).await.unwrap(),
        TABLES.iter().copied().chain([
            "registry_changes",
            "registry_revisions",
            "registry_bundles",
            "registry_candidates",
            "registry_releases",
            "ci_hosts",
            "ci_workers",
            "ci_jobs",
        ]),
        "SQLite",
    )
    .unwrap();
    let mut evals = SqliteConnection::connect_with(
        &SqliteConnectOptions::new()
            .filename(evals_file)
            .read_only(true),
    )
    .await
    .unwrap();
    require_tables(
        &sqlite_tables(&mut evals).await.unwrap(),
        EVAL_LEDGER_TABLES.iter().copied().chain(ALSO_IN_MAIN),
        "evals.sqlite",
    )
    .unwrap();
}

#[tokio::test]
async fn copy_contract_covers_the_complete_migrated_schema() {
    let dir = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
    let store = Store::connect_without_template(&url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    copy_schema_contract(&store, &dir.path().join("evals.sqlite")).await;
    store.close_for_test().await;
}
