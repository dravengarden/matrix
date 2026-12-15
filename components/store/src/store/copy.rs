//! One-time, fail-closed durable-store copy operations.

use crate::store::observed_sql as sql;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::str::FromStr as _;
use std::time::Duration;

use anyhow::{Context as _, Result};
use futures::TryStreamExt as _;
use serde::Serialize;
use sqlx::postgres::PgConnection;
use sqlx::sqlite::{SqliteConnectOptions, SqliteConnection, SqliteJournalMode, SqliteSynchronous};
use sqlx::{Connection as _, Row as _};

use super::eval_facts::{durable_sqlite_path, evals_path, migrate_evals_sqlite};
use super::sqlite::SqliteStorage;

const TABLES: &[&str] = &[
    "provider_account_registries",
    "provider_account_operations",
    "provider_account_stops",
    "provider_account_agent_stops",
    "provider_account_controls",
    "provider_account_fences",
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
    "session_agents",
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
    "eval_meta",
    "eval_account_windows",
];

#[derive(Debug, Serialize)]
pub struct StoreCopyReport {
    source_backend: &'static str,
    destination_backend: &'static str,
    tables: BTreeMap<String, u64>,
    total_rows: u64,
    destination_bytes: u64,
    foreign_key_check: &'static str,
    integrity_check: &'static str,
}

#[derive(Debug)]
struct PgColumn {
    name: String,
    data_type: String,
}

fn quote_identifier(identifier: &str) -> Result<String> {
    anyhow::ensure!(
        !identifier.is_empty()
            && identifier
                .bytes()
                .all(|byte| byte.is_ascii_lowercase() || byte.is_ascii_digit() || byte == b'_'),
        "unsafe SQL identifier {identifier:?}"
    );
    Ok(format!("\"{identifier}\""))
}

fn source_column_name<'a>(
    destination: &str,
    source: &'a BTreeMap<String, PgColumn>,
) -> Option<&'a str> {
    if let Some((name, _)) = source.get_key_value(destination) {
        return Some(name);
    }
    // The shipped auth_audit_events schemas use detail (PG jsonb) and
    // detail_json (SQLite text). Keep the exact legacy alias in the copy
    // contract rather than dropping the column or changing a migration.
    if destination == "detail_json" {
        return source
            .get_key_value("detail")
            .filter(|(_, column)| matches!(column.data_type.as_str(), "json" | "jsonb"))
            .map(|(name, _)| name.as_str());
    }
    destination
        .strip_suffix("_ms")
        .and_then(|candidate| source.get_key_value(candidate))
        .map(|(name, _)| name.as_str())
}

fn postgres_projection(destination: &str, source: &BTreeMap<String, PgColumn>) -> Result<String> {
    let source_name = source_column_name(destination, source).with_context(|| {
        format!("SQLite column {destination:?} has no PostgreSQL source column")
    })?;
    let column = source
        .get(source_name)
        .context("resolved PostgreSQL source column disappeared")?;
    let quoted_source = quote_identifier(&column.name)?;
    let expression = if column.data_type == "timestamp with time zone"
        || column.data_type == "timestamp without time zone"
    {
        format!(
            "CASE WHEN {quoted_source} IS NULL THEN NULL ELSE round(extract(epoch FROM {quoted_source}) * 1000)::bigint END"
        )
    } else if column.data_type == "bytea" {
        // Bytes travel as hex inside the JSON transport row; the SQLite
        // insert decodes them back into a BLOB (`sqlite_insert_sql`).
        format!("encode({quoted_source}, 'hex')")
    } else if matches!(column.data_type.as_str(), "json" | "jsonb") {
        // Encode the JSON document as text inside the transport row. Otherwise
        // row_to_json + json_extract collapses JSON null into SQL NULL, which
        // would turn an invalid execution binding into legacy local execution.
        format!("{quoted_source}::text")
    } else {
        quoted_source
    };
    Ok(format!(
        "{expression} AS {}",
        quote_identifier(destination)?
    ))
}

fn ensure_column_contract(
    table: &str,
    source: &BTreeMap<String, PgColumn>,
    destination: &[String],
) -> Result<()> {
    let mapped = destination
        .iter()
        .filter_map(|column| source_column_name(column, source))
        .collect::<BTreeSet<_>>();
    let source_names = source.keys().map(String::as_str).collect::<BTreeSet<_>>();
    anyhow::ensure!(
        mapped == source_names,
        "column set for {table} does not match the copy contract: PostgreSQL {source_names:?}, mapped by SQLite {mapped:?}"
    );
    Ok(())
}

fn sqlite_insert_sql(table: &str, columns: &[String], blobs: &BTreeSet<&str>) -> Result<String> {
    let table = quote_identifier(table)?;
    let quoted = columns
        .iter()
        .map(|column| quote_identifier(column))
        .collect::<Result<Vec<_>>>()?;
    let extracted = columns
        .iter()
        .map(|column| {
            let value = format!("json_extract(?1, '$.\"{column}\"')");
            if blobs.contains(column.as_str()) {
                format!("unhex({value})")
            } else {
                value
            }
        })
        .collect::<Vec<_>>();
    Ok(format!(
        "INSERT INTO {table} ({}) SELECT {}",
        quoted.join(", "),
        extracted.join(", ")
    ))
}

/// The PostgreSQL row select and SQLite insert copying `table`: `bytea`
/// columns travel as hex and are decoded into BLOBs.
fn copy_statements(
    table: &str,
    source_columns: &BTreeMap<String, PgColumn>,
    destination_columns: &[String],
) -> Result<(String, String)> {
    let projections = destination_columns
        .iter()
        .map(|column| postgres_projection(column, source_columns))
        .collect::<Result<Vec<_>>>()?;
    let select_sql = format!(
        "SELECT row_to_json(projected)::text FROM (SELECT {} FROM {}) AS projected",
        projections.join(", "),
        quote_identifier(table)?
    );
    let blobs = destination_columns
        .iter()
        .filter(|column| {
            source_column_name(column, source_columns)
                .and_then(|name| source_columns.get(name))
                .is_some_and(|source| source.data_type == "bytea")
        })
        .map(String::as_str)
        .collect::<BTreeSet<_>>();
    Ok((
        select_sql,
        sqlite_insert_sql(table, destination_columns, &blobs)?,
    ))
}

async fn postgres_tables(source: &mut PgConnection) -> Result<BTreeSet<String>> {
    let rows: Vec<String> = sql::query_scalar(
        r"SELECT table_name
          FROM information_schema.tables
          WHERE table_schema = 'public'
            AND table_type = 'BASE TABLE'
            AND table_name <> '_sqlx_migrations'
          ORDER BY table_name",
    )
    .fetch_all(source)
    .await
    .context("listing PostgreSQL Cowboy tables")?;
    Ok(rows.into_iter().collect())
}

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

async fn postgres_columns(
    source: &mut PgConnection,
    table: &str,
) -> Result<BTreeMap<String, PgColumn>> {
    let rows = sql::query(
        r"SELECT column_name, data_type
          FROM information_schema.columns
          WHERE table_schema = 'public' AND table_name = $1
          ORDER BY ordinal_position",
    )
    .bind(table)
    .fetch_all(source)
    .await
    .with_context(|| format!("listing PostgreSQL columns for {table}"))?;
    rows.into_iter()
        .map(|row| {
            let name: String = row.try_get("column_name")?;
            let data_type: String = row.try_get("data_type")?;
            Ok((name.clone(), PgColumn { name, data_type }))
        })
        .collect::<std::result::Result<_, sqlx::Error>>()
        .with_context(|| format!("decoding PostgreSQL columns for {table}"))
}

async fn sqlite_columns(destination: &mut SqliteConnection, table: &str) -> Result<Vec<String>> {
    let sql = format!("PRAGMA table_info({})", quote_identifier(table)?);
    let rows = sql::query(&sql)
        .fetch_all(destination)
        .await
        .with_context(|| format!("listing SQLite columns for {table}"))?;
    rows.into_iter()
        .map(|row| row.try_get("name"))
        .collect::<std::result::Result<_, sqlx::Error>>()
        .with_context(|| format!("decoding SQLite columns for {table}"))
}

/// Copy a complete PostgreSQL Cowboy store from one read-only snapshot into
/// two newly created SQLite files. A failed copy removes both destinations.
pub async fn postgres_to_sqlite(
    source_url: &str,
    destination_url: &str,
    artifact_dir: PathBuf,
) -> Result<StoreCopyReport> {
    anyhow::ensure!(
        source_url.starts_with("postgres://") || source_url.starts_with("postgresql://"),
        "store-copy source must be PostgreSQL"
    );
    anyhow::ensure!(
        destination_url.starts_with("sqlite:"),
        "store-copy destination must be SQLite"
    );
    let options = SqliteConnectOptions::from_str(destination_url)
        .context("parsing SQLite destination URL")?
        .foreign_keys(true)
        .journal_mode(SqliteJournalMode::Wal)
        .synchronous(SqliteSynchronous::Normal)
        .busy_timeout(Duration::from_secs(5));
    let main = durable_sqlite_path(destination_url, &options)?
        .context("store-copy requires a file-backed SQLite destination")?;

    let evals = evals_path(&main)?;
    validate_copy_target(&main)?;
    validate_copy_target(&evals)?;
    reserve_copy_target(&main)?;
    if let Err(error) = reserve_copy_target(&evals) {
        remove_copy_target(&main);
        return Err(error);
    }

    let result = copy_files(source_url, destination_url, artifact_dir, &options, &evals).await;
    if result.is_err() {
        remove_copy_target(&main);
        remove_copy_target(&evals);
    }
    result
}

fn sidecar(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

fn validate_copy_target(path: &Path) -> Result<()> {
    let parent = path
        .parent()
        .filter(|dir| !dir.as_os_str().is_empty())
        .unwrap_or(Path::new("."));
    anyhow::ensure!(
        parent.symlink_metadata()?.is_dir(),
        "unsafe SQLite destination directory {}",
        parent.display()
    );
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let target = sidecar(path, suffix);
        match target.symlink_metadata() {
            Ok(_) => anyhow::bail!(
                "refusing to overwrite SQLite destination {}",
                target.display()
            ),
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
            Err(error) => {
                return Err(error).with_context(|| format!("checking {}", target.display()));
            }
        }
    }
    Ok(())
}

fn reserve_copy_target(path: &Path) -> Result<()> {
    use std::os::unix::fs::OpenOptionsExt as _;
    std::fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .mode(0o600)
        .open(path)
        .with_context(|| format!("reserving new SQLite destination {}", path.display()))?;
    Ok(())
}

fn remove_copy_target(path: &Path) {
    for suffix in ["", "-wal", "-shm", "-journal"] {
        let target = sidecar(path, suffix);
        if let Err(error) = std::fs::remove_file(&target)
            && error.kind() != std::io::ErrorKind::NotFound
        {
            tracing::error!(%error, path = %target.display(), "failed to remove incomplete SQLite copy");
        }
    }
}

async fn copy_files(
    source_url: &str,
    destination_url: &str,
    artifact_dir: PathBuf,
    options: &SqliteConnectOptions,
    evals_path: &Path,
) -> Result<StoreCopyReport> {
    let main_storage = SqliteStorage::connect(destination_url, artifact_dir).await?;
    let migrated = main_storage.migrate().await;
    main_storage.pool.close().await;
    drop(main_storage);
    migrated?;

    let mut source = PgConnection::connect(source_url)
        .await
        .context("connecting to PostgreSQL source")?;
    let mut main = SqliteConnection::connect_with(options)
        .await
        .context("connecting to SQLite destination")?;
    let mut evals = SqliteConnection::connect_with(&options.clone().filename(evals_path))
        .await
        .context("connecting to evals.sqlite destination")?;

    let result = copy_snapshot(&mut source, &mut main, &mut evals).await;
    let main_closed = main.close().await.context("closing SQLite destination");
    let evals_closed = evals
        .close()
        .await
        .context("closing evals.sqlite destination");
    let tables = result?;
    main_closed?;
    evals_closed?;

    let mut destination_bytes = 0;
    for path in [options.get_filename(), evals_path] {
        destination_bytes += std::fs::metadata(path)
            .with_context(|| format!("reading {} metadata", path.display()))?
            .len();
    }
    Ok(StoreCopyReport {
        source_backend: "postgresql",
        destination_backend: "sqlite",
        total_rows: tables.values().copied().sum(),
        tables,
        destination_bytes,
        foreign_key_check: "ok",
        integrity_check: "ok",
    })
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

const P10C_TABLES: &[&str] = &[
    "p10_account_grants",
    "p10_management_profiles",
    "p10_profile_bindings",
];
const P10B_TABLES: &[&str] = &[
    "p10_admission_freezes",
    "p10_admission_records",
    "p10_reservation_ledger",
];
const P9B_TABLES: &[&str] = &[
    "specialized_tool_grants",
    "specialized_tool_holds",
    "custom_endpoints",
    "passive_spend_ledger",
];
const SUPPLY_TABLES: &[&str] = &[
    "providers",
    "models",
    "offerings",
    "agent_offering_shortlists",
];
const POLICY_TABLES: &[&str] = &[
    "skills",
    "agent_skills",
    "mcp_servers",
    "agent_mcp_servers",
    "policy_profiles",
    "agent_policy_profiles",
    "session_policy_intents",
];

struct SourceEras {
    legacy: bool,
    skipped: BTreeSet<&'static str>,
}

impl SourceEras {
    fn skips(&self, table: &str) -> bool {
        self.skipped.contains(table)
    }
}

async fn check_source(snapshot: &mut PgConnection) -> Result<SourceEras> {
    let available = postgres_tables(snapshot).await?;
    let mut skipped = BTreeSet::new();
    for (tables, min_migration) in [
        (P10C_TABLES, 149_i64),
        (P10B_TABLES, 148_i64),
        (P9B_TABLES, 147_i64),
        (&["pi_dispatch_reservations"][..], 146_i64),
    ] {
        let missing = tables.iter().all(|name| !available.contains(*name));
        if missing
            && !sql::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM _sqlx_migrations WHERE version >= $1 AND success)",
            )
            .bind(min_migration)
            .fetch_one(&mut *snapshot)
            .await?
        {
            skipped.extend(tables.iter().copied());
        }
    }
    if SUPPLY_TABLES.iter().all(|name| !available.contains(*name)) {
        skipped.extend(SUPPLY_TABLES.iter().copied());
    }
    let legacy = POLICY_TABLES.iter().all(|name| !available.contains(*name))
        && !postgres_columns(snapshot, "sessions")
            .await?
            .contains_key("required_policy_schema")
        && !postgres_columns(snapshot, "session_agents")
            .await?
            .keys()
            .any(|key| matches!(key.as_str(), "policy_digest" | "policy_snapshot"));
    if legacy {
        skipped.extend(POLICY_TABLES.iter().copied());
    }
    let eras = SourceEras { legacy, skipped };
    require_tables(
        &available,
        TABLES
            .iter()
            .chain(EVAL_LEDGER_TABLES)
            .copied()
            .filter(|name| !eras.skips(name)),
        "PostgreSQL",
    )?;
    Ok(eras)
}

async fn copy_snapshot(
    source: &mut PgConnection,
    main: &mut SqliteConnection,
    evals: &mut SqliteConnection,
) -> Result<BTreeMap<String, u64>> {
    migrate_evals_sqlite(evals).await?;
    let mut snapshot = sql::begin_conn(source)
        .await
        .context("starting source snapshot")?;
    sql::query("SET TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY")
        .execute(&mut *snapshot)
        .await
        .context("configuring source snapshot")?;
    let eras = check_source(&mut snapshot).await?;
    require_tables(
        &sqlite_tables(main).await?,
        TABLES.iter().copied(),
        "SQLite",
    )?;
    require_tables(
        &sqlite_tables(evals).await?,
        EVAL_LEDGER_TABLES.iter().copied(),
        "evals.sqlite",
    )?;

    let core_owned: i64 = sql::query_scalar("SELECT COUNT(*) FROM core_security_authority")
        .fetch_one(&mut *snapshot)
        .await?;
    anyhow::ensure!(
        core_owned == 0,
        "store-copy cannot relocate core-owned security; it requires a separate namespace/authority migration"
    );

    let mut main_tx = sql::begin_conn(main)
        .await
        .context("starting SQLite copy transaction")?;
    for table in ["machines", "cardea_operation_capacity"] {
        sql::query(&format!("DELETE FROM {}", quote_identifier(table)?))
            .execute(&mut *main_tx)
            .await
            .with_context(|| format!("clearing bootstrap rows in {table}"))?;
    }
    let mut evals_tx = sql::immediate_conn(evals, "copy_eval_ledger")
        .await
        .context("starting evals.sqlite copy transaction")?;
    sql::query("DELETE FROM eval_meta")
        .execute(&mut *evals_tx)
        .await
        .context("clearing eval ledger metadata")?;

    let mut copied = BTreeMap::new();
    for (destination, tables) in [
        (&mut *main_tx, TABLES),
        (&mut *evals_tx, EVAL_LEDGER_TABLES),
    ] {
        for &table in tables {
            if eras.skips(table) {
                copied.insert(table.to_owned(), 0);
                continue;
            }
            if table == "eval_session_rollup_dirty" {
                // Copy the source queue verbatim after the hourly dirty
                // trigger has marked the hours copied from the source.
                sql::query("DELETE FROM eval_session_rollup_dirty")
                    .execute(&mut *destination)
                    .await?;
            }
            copied.insert(
                table.to_owned(),
                copy_table(&mut snapshot, destination, table, eras.legacy).await?,
            );
        }
        verify_copy_counts(destination, tables, &copied).await?;
        check_sqlite_integrity(destination).await?;
    }
    let foreign_key_violations = sql::query("PRAGMA foreign_key_check")
        .fetch_all(&mut *main_tx)
        .await
        .context("checking SQLite foreign keys")?;
    anyhow::ensure!(
        foreign_key_violations.is_empty(),
        "SQLite foreign_key_check reported {} violation(s)",
        foreign_key_violations.len()
    );

    sql::commit(main_tx)
        .await
        .context("committing SQLite copy")?;
    sql::commit(evals_tx)
        .await
        .context("committing evals.sqlite copy")?;
    sql::rollback(snapshot)
        .await
        .context("closing PostgreSQL source snapshot")?;
    Ok(copied)
}

async fn check_sqlite_integrity(destination: &mut SqliteConnection) -> Result<()> {
    let integrity: Vec<String> = sql::query_scalar("PRAGMA quick_check")
        .fetch_all(destination)
        .await
        .context("checking SQLite database integrity")?;
    anyhow::ensure!(
        integrity == ["ok"],
        "SQLite quick_check failed: {integrity:?}"
    );
    Ok(())
}

async fn copy_table(
    source: &mut PgConnection,
    destination: &mut SqliteConnection,
    table: &str,
    legacy: bool,
) -> Result<u64> {
    eprintln!("copying {table}...");
    let source_columns = postgres_columns(source, table).await?;
    let mut destination_columns = sqlite_columns(destination, table).await?;
    if legacy {
        destination_columns.retain(|c| {
            !matches!(
                (table, c.as_str()),
                ("sessions", "required_policy_schema")
                    | ("session_agents", "policy_snapshot" | "policy_digest")
            )
        });
    }
    ensure_column_contract(table, &source_columns, &destination_columns)?;
    let (select_sql, insert_sql) = copy_statements(table, &source_columns, &destination_columns)?;
    let mut rows = sql::query_scalar::<_, String>(&select_sql).fetch(source);
    let mut count = 0_u64;
    while let Some(row) = rows
        .try_next()
        .await
        .with_context(|| format!("reading PostgreSQL row from {table}"))?
    {
        sql::query(&insert_sql)
            .bind(row)
            .execute(&mut *destination)
            .await
            .with_context(|| format!("writing SQLite row to {table}"))?;
        count = count.saturating_add(1);
        if count.is_multiple_of(10_000) {
            eprintln!("copied {table}: {count} rows");
        }
    }

    eprintln!("copied {table}: {count} rows complete");
    Ok(count)
}

async fn verify_copy_counts(
    destination: &mut SqliteConnection,
    tables: &[&str],
    copied: &BTreeMap<String, u64>,
) -> Result<()> {
    for &table in tables {
        let query = format!("SELECT COUNT(*) FROM {}", quote_identifier(table)?);
        let destination_count: i64 = sql::query_scalar(&query)
            .fetch_one(&mut *destination)
            .await
            .with_context(|| format!("counting copied SQLite table {table}"))?;
        let count = copied[table];
        anyhow::ensure!(
            u64::try_from(destination_count).ok() == Some(count),
            "row-count mismatch for {table}: source {count}, destination {destination_count}"
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::super::fixtures::TestPool;
    use super::*;

    use super::super::{Store, fixtures::session};

    const ACCOUNT: &str = "12345678-1234-1234-1234-123456789abc";
    const REVISION: &str = r#"INSERT INTO agent_revisions VALUES ('o','a',1,1,'{"runtime":"codex","backend_id":"codex.openai","account_id":"12345678-1234-1234-1234-123456789abc","model":null,"effort":null,"override_policy":{},"placement":{},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{},"concurrency":1,"roles":["review"],"unattended_eligible":true}')"#;

    async fn seed_readers(store: &Store) {
        store.migrate().await.unwrap();
        store.migrate().await.unwrap();
        assert!(store.agent("o", "a").await.unwrap().is_none());
        store.insert_session(&session("s")).await.unwrap();
        let legacy = store.session_agent_scope("s", 1).await.unwrap().unwrap();
        assert!(
            legacy.agent_id.is_none()
                && legacy.agent_revision.is_none()
                && legacy.backend_id.is_none()
        );
        for statement in [
            r#"INSERT INTO provider_account_registries VALUES ('o',1,'{"revision":1,"accounts":[{"id":"12345678-1234-1234-1234-123456789abc","provider_id":"codex","label":"test","enabled":true}],"defaults":{}}')"#,
            "INSERT INTO account_metadata VALUES ('o','12345678-1234-1234-1234-123456789abc','openai','api_key','key-v1','portable','unset',1,'codex',NULL,'allow')",
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('o','a','Agent',FALSE,1,NULL)",
            REVISION,
            r#"INSERT INTO routes(owner_user_id,id,role,class,schema_version,agent_ids,revision,pinned_revisions) VALUES ('o','route','review','routine',1,'["a"]',1,NULL)"#,
            r#"INSERT INTO binding_snapshots VALUES ('o','snap','a',1,1,'{"schema":1,"agent_id":"a","agent_revision":1,"placement":{},"owner_user_id":"o","automation_id":"auto","revision_id":"rev"}','sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')"#,
            "INSERT INTO automations(id,owner_user_id,slug,title,state,created_at_ms,updated_at_ms) VALUES ('auto','o','foo','foo','pending_approval',0,0)",
            "INSERT INTO automation_revisions(id,automation_id,owner_user_id,revision_seq,approval_status,definition_digest,context_tree_digest,bundle_bytes,canonical_config_json,prompt_text,context_files_json,pinned_files_json,execution_machine_id,runtime_machine_id,execution_profile,provider_id,created_at_ms) VALUES ('rev','auto','o',1,'pending','d','t',1,'{}','p','{}','{}','e','r','read_only_offline','codex',0)",
            "INSERT INTO automation_revision_bindings(revision_id,owner_user_id,snapshot_id,digest_version,snapshot_digest) VALUES ('rev','o','snap',2,'sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa')",
            "UPDATE session_agents SET agent_id='a',agent_revision=1,backend_id='codex.openai' WHERE session_id='s'",
        ] {
            store.execute_for_test(statement).await.unwrap();
        }
        assert!(store.execute_for_test(REVISION).await.is_err());
        store.migrate().await.unwrap();
        check_readers(store).await;
    }

    async fn check_readers(store: &Store) {
        let metadata = store.account_metadata("o", ACCOUNT).await.unwrap().unwrap();
        assert_eq!(metadata.identity_version, 1);
        assert_eq!(metadata.agent_initiated_use.as_deref(), Some("allow"));
        assert!(store.agent("other", "a").await.unwrap().is_none());
        assert_eq!(
            store
                .agent_route("o", "route")
                .await
                .unwrap()
                .unwrap()
                .agent_ids,
            ["a"]
        );
        assert!(store.automation_binding("other", "rev").await.is_err());
        assert_eq!(
            store.automation_binding("o", "rev").await.unwrap(),
            store.binding_snapshot("o", "snap").await.unwrap()
        );
        assert_eq!(
            store
                .session_agent_scope("s", 1)
                .await
                .unwrap()
                .unwrap()
                .agent_revision,
            Some(1)
        );
        assert!(store.session_agent_scope("s", 2).await.unwrap().is_none());
    }

    #[tokio::test]
    async fn portolan_route_survives_new_head() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &format!("sqlite://{}", dir.path().join("state.sqlite").display()),
            dir.path().join("artifacts"),
        )
        .await
        .unwrap();
        seed_readers(&store).await;
        store
            .execute_for_test(r#"UPDATE routes SET pinned_revisions='{"a":1}'"#)
            .await
            .unwrap();
        store.execute_for_test("INSERT INTO agent_revisions(owner_user_id,agent_id,revision,schema_version,payload) SELECT owner_user_id,agent_id,2,schema_version,payload FROM agent_revisions WHERE agent_id='a'").await.unwrap();
        store
            .execute_for_test("UPDATE agents SET current_revision=2 WHERE id='a'")
            .await
            .unwrap();
        let route = store.agent_route("o", "route").await.unwrap().unwrap();
        assert_eq!(route.pins.unwrap()["a"], 1);
    }
    #[tokio::test]
    async fn reader_floor_preserves_binding_rows() {
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        seed_readers(&store).await;
        store
            .execute_for_test("UPDATE agents SET current_revision=2")
            .await
            .unwrap();
        assert!(store.agent("o", "a").await.is_err());
        assert!(
            store
                .automation_binding("o", "rev")
                .await
                .unwrap()
                .is_some()
        );
        store
            .execute_for_test("UPDATE agent_revisions SET schema_version=2")
            .await
            .unwrap();
        assert!(store.automation_binding("o", "rev").await.is_err());
        store
            .execute_for_test("UPDATE agent_revisions SET schema_version=1,payload='{}'")
            .await
            .unwrap();
        assert!(store.agent_revision("o", "a", 1).await.is_err());
        store
            .execute_for_test("UPDATE routes SET agent_ids='[\"missing\"]'")
            .await
            .unwrap();
        assert!(store.agent_route("o", "route").await.is_err());
        store
            .execute_for_test("UPDATE account_metadata SET account_id='missing'")
            .await
            .unwrap();
        assert!(store.account_metadata("o", "missing").await.is_err());
        store
            .execute_for_test("UPDATE session_agents SET agent_revision=NULL")
            .await
            .unwrap();
        assert!(store.session_agent_scope("s", 1).await.is_err());
        store.close_for_test().await;
    }

    async fn check_replacement_fences(store: &Store) {
        use crate::session_folders::defaults::DefaultKey;
        let stale = serde_json::from_value::<crate::session_folders::SessionFolder>(
            serde_json::json!({"id":"p5-folder","owner":"o","name":"Inbox","position":1,"defaults":{"default_agent_id":"z"}})
        ).unwrap();
        assert!(
            store
                .replace_session_folders(Some("o"), &[stale])
                .await
                .is_err()
        );
        let folders = store.load_session_folders().await.unwrap();
        let folder = folders.iter().find(|f| f.id == "p5-folder").unwrap();
        assert_eq!(
            folder.defaults[&DefaultKey::DefaultAgentId].as_deref(),
            Some("a")
        );
        let inputs = store.replacement_inputs("o", "a", ACCOUNT).await.unwrap();
        assert_eq!(inputs.folders["p5-folder"], 2);
        assert_eq!(inputs.aliases["z"], 1);
        assert_eq!(
            store
                .replacement_receipt("o", "op", "digest")
                .await
                .unwrap()
                .unwrap()["id"],
            "a"
        );
        for statement in [
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,alias_of) VALUES('other','cross','Cross',TRUE,1,'a')",
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,slug) VALUES('o','dup','Duplicate',FALSE,1,'codex-old')",
        ] {
            assert!(store.execute_for_test(statement).await.is_err());
        }
    }

    async fn check_reverse(source: &Store, target: &Store) {
        let TestPool::Postgres(pg) = source.test_pool() else {
            panic!()
        };
        let TestPool::Sqlite(db) = target.test_pool() else {
            panic!()
        };
        let alias: (String, String, String) = sql::query_as(
            "SELECT slug,alias_of,model_override FROM agents WHERE owner_user_id='o' AND id='z'",
        )
        .fetch_one(db)
        .await
        .unwrap();
        assert_eq!(alias, ("codex-old".into(), "a".into(), "legacy".into()));
        assert!(
            target
                .agent_route("o", "route")
                .await
                .unwrap()
                .unwrap()
                .overlay
                .is_some()
        );
        // Rehearse reverse restore in the isolated fixture, using the actual
        // SQLite columns and PostgreSQL row types, with FK checks enabled.
        let floor = [
            "account_metadata",
            "identities",
            "entitlements",
            "quota_pools",
            "provider_accounts",
        ];
        let mut restore = sql::begin(pg).await.unwrap();
        for table in floor.iter().rev() {
            sql::query(&format!("DELETE FROM {table}"))
                .execute(&mut *restore)
                .await
                .unwrap();
        }
        for table in [
            "account_metadata",
            "identities",
            "entitlements",
            "quota_pools",
            "provider_accounts",
            "agents",
            "agent_revisions",
            "routes",
            "binding_snapshots",
            "automation_revision_bindings",
        ] {
            let filter = if table == "agents" {
                " WHERE id='a'"
            } else {
                ""
            };
            let mut row: serde_json::Value =
                sql::query_scalar(&format!("SELECT row_to_json(t) FROM {table} t{filter}"))
                    .fetch_one(pg)
                    .await
                    .unwrap();
            if table == "agents" {
                assert_eq!(row["archived"], false);
                row["archived"] = 0.into();
            }
            let columns = sqlite_columns(&mut db.acquire().await.unwrap(), table)
                .await
                .unwrap();
            let pairs = columns
                .iter()
                .map(|c| format!("'{c}',{c}"))
                .collect::<Vec<_>>()
                .join(",");
            let copied: serde_json::Value =
                sql::query_scalar(&format!("SELECT json_object({pairs}) FROM {table}{filter}"))
                    .fetch_one(db)
                    .await
                    .unwrap();
            assert_eq!(row, copied);
            if floor.contains(&table) {
                let restored:serde_json::Value=sql::query_scalar(&format!(
                    "INSERT INTO {table} AS t SELECT * FROM json_populate_record(NULL::{table},$1::json) RETURNING row_to_json(t)"
                )).bind(copied).fetch_one(&mut *restore).await.unwrap();
                assert_eq!(row, restored);
            }
        }
        sql::query("DELETE FROM agents WHERE id='z'")
            .execute(&mut *restore)
            .await
            .unwrap();
        sql::query("INSERT INTO agents(owner_user_id,id,name,archived,current_revision,slug,alias_of,model_override) VALUES('o','z','Old',TRUE,1,$1,$2,$3)").bind(alias.0).bind(alias.1).bind(alias.2).execute(&mut *restore).await.unwrap();
        sql::rollback(restore).await.unwrap();
    }
    async fn check_dispatch_replay(source: &Store) {
        assert!(
            source
                .reserve_pi_dispatch(
                    "owner",
                    1,
                    ACCOUNT,
                    "paid",
                    &"c".repeat(64),
                    &"d".repeat(64)
                )
                .await
                .unwrap_err()
                .to_string()
                .contains("requires reconciliation")
        );
    }

    async fn seed_p10b_copy(source: &Store) -> crate::store::admission_ledger::P10ReservationKey {
        use crate::store::admission_ledger::{
            NewP10Reservation, P10HardKind, P10ReservationKey, P10ReservationTransition,
        };
        for statement in [
            "ALTER TABLE p10_reservation_ledger ADD CONSTRAINT p10_durable_sync CHECK(current_setting('synchronous_commit')='on')",
            "INSERT INTO p10_admission_records VALUES ('o','adm-00000001','s',0,'eff-00000001','op-p10-1',repeat('e',64),1,1,'[[\"global\",\"launch\"]]',repeat('c',64),'pre_p7',NULL,NULL,'{}','Ovh','Hawk','g1',repeat('d',64),1,'admitted',NULL,1000)",
        ] {
            source.execute_for_test(statement).await.unwrap();
        }
        source
            .p10_hold_bound(
                &["global"],
                &["launch"],
                &NewP10Reservation {
                    owner_user_id: "o".into(),
                    operation_id: "op-p10-1".into(),
                    effect_id: "eff-00000001".into(),
                    pool: "pool-main".into(),
                    window_id: "w-2026-12".into(),
                    kind: P10HardKind::UsdMicros,
                    intent_digest: "e".repeat(64),
                    policy_revision: 1,
                    pricing_revision: 1,
                    lease_epoch: 1,
                    limit_amount: 100_000,
                    bound_amount: Some(25_000),
                    admission_id: Some("adm-00000001".into()),
                    now_ms: 1000,
                },
            )
            .await
            .unwrap();
        let key = P10ReservationKey {
            owner_user_id: "o".into(),
            operation_id: "op-p10-1".into(),
            effect_id: "eff-00000001".into(),
            pool: "pool-main".into(),
            window_id: "w-2026-12".into(),
            kind: P10HardKind::UsdMicros,
        };
        source
            .p10_transition_reservation(&key, &P10ReservationTransition::MarkUnknown, 1001)
            .await
            .unwrap();
        source
            .execute_for_test(
                "INSERT INTO p10_admission_freezes VALUES ('global','launch','frozen',FALSE,'cutover-drain',1,NULL,NULL,1000,1000,NULL,TRUE,TRUE,1)",
            )
            .await
            .unwrap();
        key
    }

    async fn check_p10b_copy(
        target: &Store,
        key: &crate::store::admission_ledger::P10ReservationKey,
    ) {
        use crate::store::admission_ledger::{P10FreezeState, P10ReservationState};
        let freeze = target
            .load_p10_admission_freeze("global", "launch")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(freeze.state, P10FreezeState::Frozen);
        assert!(!freeze.enforcement_enabled);
        let adm = target
            .load_p10_admission("o", "adm-00000001")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(adm.session_id, "s");
        assert_eq!(adm.intent_digest, "e".repeat(64));
        assert_eq!(adm.policy_revision, 1);
        assert_eq!(adm.pricing_revision, 1);
        assert_eq!(
            adm.freeze_keys,
            vec![("global".to_owned(), "launch".to_owned())]
        );
        let res = target.load_p10_reservation(key).await.unwrap().unwrap();
        assert_eq!(res.state, P10ReservationState::Unknown);
        assert_eq!(res.bound_amount, 25_000);
        assert_eq!(
            res.freeze_keys,
            vec![("global".to_owned(), "launch".to_owned())]
        );
    }

    #[allow(clippy::too_many_lines)]
    async fn seed_p10c_copy(source: &Store) {
        use crate::store::p10_management::{
            NewP10AccountGrant, NewP10ProfileBinding, P10AccountGrantLimits, P10AccountGrantScope,
            P10BindingTargetKind, P10ProfileDependency, P10ProfileKind, PutP10ManagementProfile,
            compute_profile_payload_digest,
        };
        let p10_acct = "22222222-2222-4222-8222-222222222222";
        for stmt in [
            format!(
                r#"INSERT INTO provider_account_registries VALUES ('o-p10c',1,'{{"revision":1,"accounts":[{{"id":"{p10_acct}","provider_id":"matrix-pi","label":"OpenRouter","enabled":true}}],"defaults":{{}}}}')"#
            ),
            format!(
                "INSERT INTO account_metadata VALUES ('o-p10c','{p10_acct}','openrouter','api_key','ordinary-api-key-v1','portable','ready',1,'matrix-pi',NULL,'allow')"
            ),
            format!(
                "INSERT INTO identities VALUES ('o-p10c','idn-p10c-001','openrouter',NULL,'OpenRouter','{p10_acct}',1)"
            ),
            format!(
                "INSERT INTO entitlements VALUES ('o-p10c','ent-p10c-001','idn-p10c-001','openrouter','api_key','{p10_acct}',1)"
            ),
            format!(
                "INSERT INTO provider_accounts VALUES ('o-p10c','{p10_acct}','ent-p10c-001')"
            ),
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,generation_key) VALUES ('o-p10c','ag-p10c','P10 Agent',FALSE,1,NULL)".into(),
            format!(
                r#"INSERT INTO agent_revisions VALUES ('o-p10c','ag-p10c',1,1,'{{"runtime":"codex","backend_id":"codex.openai","account_id":"{p10_acct}","model":null,"effort":null,"override_policy":{{}},"placement":{{}},"tools":[],"mcp_bindings":[],"skills":[],"budgets":{{}},"concurrency":1,"roles":["review"],"unattended_eligible":true}}')"#
            ),
        ] {
            source.execute_for_test(&stmt).await.unwrap();
        }
        source
            .p10_issue_account_grant(&NewP10AccountGrant {
                owner_user_id: "o-p10c".into(),
                grant_id: Some("grt-p10c-001".into()),
                grantee_principal: "member-bob".into(),
                account_id: p10_acct.into(),
                credential_id: "cred-1".into(),
                entitlement_id: "ent-p10c-001".into(),
                credential_schema: "ordinary-api-key-v1".into(),
                allowed_tasks: vec!["agentic".into()],
                allowed_agents: vec!["ag-p10c".into()],
                allowed_offerings: vec!["off-00000001".into()],
                scope: P10AccountGrantScope {
                    runtime: Some("pi".into()),
                    provider: Some("openrouter".into()),
                    credential_realm: Some("ordinary".into()),
                    workspace_ids: vec!["ws-1".into()],
                    allow_agent_initiated: false,
                },
                limits: P10AccountGrantLimits {
                    max_usd_micros: Some(500_000),
                    max_tokens: Some(100_000),
                    max_concurrency: Some(2),
                    max_requests_per_window: Some(10),
                    window_seconds: Some(3600),
                },
                expires_at_ms: 9_999_999_999_999,
                now_ms: 1000,
            })
            .await
            .unwrap();
        let env_payload = r#"{"runtime":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true},"execution":{"classes":["host_confined"],"drivers":["systemd"],"isolated":true,"mounts":["repo"],"network":{"allow":["api.openrouter.ai"],"deny":[],"require":[]},"mediated_egress":true}}"#;
        let env_digest = compute_profile_payload_digest(env_payload, &[]).unwrap();
        source
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: "o-p10c".into(),
                    kind: P10ProfileKind::EnvironmentProfile,
                    slug: "base-env".into(),
                    expected_revision: 0,
                    payload_json: env_payload.into(),
                    dependencies: vec![],
                    payload_digest: env_digest,
                    archived: false,
                    actor_id: "person:o-p10c".into(),
                    operation_id: "op-p10c-env-1".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 999,
                },
                None,
            )
            .await
            .unwrap();
        let dep = P10ProfileDependency {
            kind: P10ProfileKind::EnvironmentProfile,
            slug: "base-env".into(),
            revision: 1,
        };
        let payload = r#"{"runtime":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"execution":{"required":["hawk"],"preferred":[],"resources":{"cpu_millis":1000,"memory_mib":512,"slots":1}},"descendants":{"runtime":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}},"execution":{"required":null,"preferred":[],"resources":{"cpu_millis":0,"memory_mib":0,"slots":0}}}}"#;
        let digest = compute_profile_payload_digest(payload, std::slice::from_ref(&dep)).unwrap();
        source
            .p10_put_management_profile(
                &PutP10ManagementProfile {
                    owner_user_id: "o-p10c".into(),
                    kind: P10ProfileKind::PlacementProfile,
                    slug: "default-hawk".into(),
                    expected_revision: 0,
                    payload_json: payload.into(),
                    dependencies: vec![dep],
                    payload_digest: digest.clone(),
                    archived: false,
                    actor_id: "person:o-p10c".into(),
                    operation_id: "op-p10c-profile-1".into(),
                    agent_session: None,
                    portolan_base: None,
                    portolan_digest: None,
                    privileged: false,
                    now_ms: 1000,
                },
                None,
            )
            .await
            .unwrap();
        source
            .p10_bind_profile_revision(
                &NewP10ProfileBinding {
                    owner_user_id: "o-p10c".into(),
                    target_kind: P10BindingTargetKind::Agent,
                    target_id: "ag-p10c".into(),
                    target_revision: 1,
                    profile_kind: P10ProfileKind::PlacementProfile,
                    profile_slug: "default-hawk".into(),
                    profile_revision: 1,
                    payload_digest: digest,
                    operation_id: "op-p10c-bind-1".into(),
                    agent_session: None,
                    privileged: false,
                    portolan_base: None,
                    portolan_digest: None,
                    expected_prior_digest: None,
                    now_ms: 1001,
                },
                None,
            )
            .await
            .unwrap();
    }

    async fn check_p10c_copy(target: &Store) {
        use crate::store::p10_management::{
            P10BindingTargetKind, P10ProfileDependency, P10ProfileKind,
        };
        let grant = target
            .p10_get_account_grant("o-p10c", "grt-p10c-001")
            .await
            .unwrap()
            .unwrap();
        assert_eq!(grant.grantee_principal, "member-bob");
        assert_eq!(grant.credential_schema, "ordinary-api-key-v1");
        let grantee_views = target
            .p10_list_grantee_active_grants("member-bob", 2000)
            .await
            .unwrap();
        assert_eq!(grantee_views.len(), 1);
        assert_eq!(grantee_views[0].grant_id, "grt-p10c-001");
        let prof = target
            .p10_get_management_profile(
                "o-p10c",
                P10ProfileKind::PlacementProfile,
                "default-hawk",
                None,
            )
            .await
            .unwrap()
            .unwrap();
        assert_eq!(prof.revision, 1);
        assert_eq!(prof.actor_id, "person:o-p10c");
        assert_eq!(
            prof.dependencies,
            vec![P10ProfileDependency {
                kind: P10ProfileKind::EnvironmentProfile,
                slug: "base-env".into(),
                revision: 1,
            }]
        );
        let bindings = target
            .p10_list_profile_bindings("o-p10c", P10BindingTargetKind::Agent, "ag-p10c", Some(1))
            .await
            .unwrap();
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].profile_slug, "default-hawk");
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres"]
    async fn postgres_reader_floor_copy() {
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap();
        let dir = tempfile::tempdir().unwrap();
        let artifacts = dir.path().join("artifacts");
        // Exercise dispatch on a connection that defaults to asynchronous commits.
        let mut async_url = url::Url::parse(&url).unwrap();
        async_url
            .query_pairs_mut()
            .append_pair("options", "-c synchronous_commit=off");
        let source = Store::connect(async_url.as_str(), artifacts.clone())
            .await
            .unwrap();
        seed_readers(&source).await;
        for statement in [
            "UPDATE agents SET slug='codex-pika' WHERE id='a'",
            "INSERT INTO agents(owner_user_id,id,name,archived,current_revision,slug,alias_of,model_override) VALUES('o','z','Old',TRUE,1,'codex-old','a','legacy')",
            r#"UPDATE routes SET schema_version=2,overlay='{"version":1,"allowed_models":["legacy"]}'"#,
            "INSERT INTO identities VALUES ('o','idn-00000001','openai',NULL,'Personal','12345678-1234-1234-1234-123456789abc',2)",
            "INSERT INTO entitlements VALUES ('o','ent-00000001','idn-00000001','openai','api_key','12345678-1234-1234-1234-123456789abc',3)",
            "INSERT INTO quota_pools VALUES ('o','qpl-00000001','ent-00000001','unknown',4)",
            "INSERT INTO provider_accounts SELECT owner_user_id,account_id,'ent-00000001' FROM account_metadata",
            "INSERT INTO identities VALUES ('o','idn-00000002','openai',NULL,'Sibling','sibling',2)",
            "INSERT INTO identity_links VALUES ('o','idn-00000002','idn-00000001','openai')",
            "INSERT INTO identity_link_operations VALUES ('o','join','o','{}','idn-00000002','idn-00000001','committed')",
            "INSERT INTO quota_pools VALUES ('o','qpl-00000002','ent-00000001','account',1)",
            "INSERT INTO quota_observation_pools VALUES ('o','qpl-00000002','account',111,'key')",
            "INSERT INTO turn_cache_facts(session_id,turn_end_seq,occurred_at_ms,provider,provider_account_id,stop_reason,agent_id,agent_revision) VALUES('purged',2,111,'codex','sibling','end','a',7)",
        ] {
            source.execute_for_test(statement).await.unwrap();
        }
        let folder = serde_json::from_value(serde_json::json!({"id":"p5-folder","owner":"o","name":"Inbox","position":1,"defaults":{"default_agent_id":"z"}})).unwrap();
        source
            .replace_session_folders(Some("o"), &[folder])
            .await
            .unwrap();
        source.execute_for_test(r#"UPDATE session_folders SET defaults_json='{"default_agent_id":"a","_agent_epoch":"a"}' WHERE id='p5-folder'"#).await.unwrap();
        source
            .execute_for_test(
                r#"INSERT INTO agent_replacements VALUES('o','op','digest','{"id":"a"}')"#,
            )
            .await
            .unwrap();
        check_replacement_fences(&source).await;
        for statement in [
            "ALTER TABLE pi_dispatch_reservations ADD CONSTRAINT durable_dispatch CHECK(current_setting('synchronous_commit')='on')",
            r#"INSERT INTO provider_account_registries VALUES ('owner',1,'{"revision":1,"accounts":[{"id":"12345678-1234-1234-1234-123456789abc","provider_id":"matrix-pi","label":"test","enabled":true,"portable_credentials":true}],"defaults":{}}')"#,
            "INSERT INTO providers VALUES ('o','prv-00000001',1,'openai',repeat('a',64),'{}')",
            "INSERT INTO models VALUES ('o','mdl-00000001',1,'{}')",
            "INSERT INTO offerings VALUES ('o','off-00000001',1,'prv-00000001',1,'mdl-00000001',1,'{}')",
            "INSERT INTO agent_offering_shortlists VALUES ('o','a',1,'off-00000001',1,TRUE)",
            "INSERT INTO specialized_tool_grants VALUES ('o','stg-00000001','a',1,'relace.embed',1,'embed','off-00000001',1,'12345678-1234-1234-1234-123456789abc',1,'ent-00000001',9999999999999,1000000,100000,50000,FALSE,1000,NULL)",
            "INSERT INTO specialized_tool_holds VALUES ('o','op-embed-1','stg-00000001','embed',50000,NULL,'uncertain',NULL,1000,1000)",
            "INSERT INTO custom_endpoints VALUES ('o','custom-llm',1,'Custom LLM','https://llm.example.org/v1/chat/completions','https://llm.example.org','/v1/chat/completions','openai_chat',1,'[\"llama-3\"]',repeat('b',64),1000)",
            "INSERT INTO passive_spend_ledger VALUES ('o','rcpt-1','turn-1','12345678-1234-1234-1234-123456789abc','ent-00000001','openrouter','off-00000001',1,'mdl-00000001','pi','a',1,'anthropic','reported',4200,'api_usd','turn',1000,500,1000)",
        ] {
            source.execute_for_test(statement).await.unwrap();
        }
        let p10_key = seed_p10b_copy(&source).await;
        seed_p10c_copy(&source).await;
        source
            .reserve_pi_dispatch(
                "owner",
                1,
                ACCOUNT,
                "paid",
                &"a".repeat(64),
                &"b".repeat(64),
            )
            .await
            .unwrap();
        check_dispatch_replay(&source).await;
        let target_url = format!("sqlite://{}", dir.path().join("copy.sqlite").display());
        let report = postgres_to_sqlite(&url, &target_url, artifacts.clone())
            .await
            .unwrap();
        assert_eq!(report.tables["pi_dispatch_reservations"], 1);
        for table in SUPPLY_TABLES {
            assert_eq!(report.tables[*table], 1);
        }
        for table in P9B_TABLES {
            assert_eq!(report.tables[*table], 1);
        }
        for table in P10B_TABLES {
            assert_eq!(report.tables[*table], 1);
        }
        assert_eq!(report.tables["p10_account_grants"], 1);
        assert_eq!(report.tables["p10_management_profiles"], 2);
        assert_eq!(report.tables["p10_profile_bindings"], 1);
        assert_eq!(report.integrity_check, "ok");
        let target = Store::connect(&target_url, artifacts).await.unwrap();
        check_dispatch_replay(&target).await;
        target.migrate().await.unwrap();
        check_readers(&target).await;
        check_p10b_copy(&target, &p10_key).await;
        check_p10c_copy(&target).await;
        check_replacement_fences(&target).await;
        check_overlay_copy(&source, &target).await;
        check_reverse(&source, &target).await;
        target.close_for_test().await;
        source.close_for_test().await;
    }

    async fn check_overlay_copy(source: &Store, target: &Store) {
        let TestPool::Sqlite(pool) = target.test_pool() else {
            unreachable!()
        };
        let copied: i64=sql::query_scalar("SELECT COUNT(*) FROM identity_links l
            JOIN identity_link_operations o ON o.owner_user_id=l.owner_user_id AND o.after_id=l.primary_identity_id AND o.before_id=l.member_identity_id
            JOIN quota_observation_pools q ON q.owner_user_id=l.owner_user_id AND q.verified_pool_key='key'
            JOIN turn_cache_facts f ON f.session_id='purged' AND f.agent_id='a' AND f.agent_revision=7")
            .fetch_one(pool).await.unwrap();
        assert_eq!(copied, 1);
        // The predecessor restore fixture below expects one row per P1 relation.
        for store in [source, target] {
            for statement in [
                "DELETE FROM identity_links",
                "DELETE FROM quota_observation_pools",
                "DELETE FROM quota_pools WHERE quota_pool_id='qpl-00000002'",
                "DELETE FROM identities WHERE identity_id='idn-00000002'",
            ] {
                store.execute_for_test(statement).await.unwrap();
            }
        }
    }

    async fn copy_schema_contract(store: &super::super::Store, evals_file: Option<&Path>) {
        let all: BTreeSet<_> = TABLES.iter().chain(EVAL_LEDGER_TABLES).copied().collect();
        assert_eq!(
            all.len(),
            TABLES.len() + EVAL_LEDGER_TABLES.len(),
            "copy order contains duplicate tables"
        );
        match store.test_pool() {
            TestPool::Postgres(pool) => {
                let mut conn = pool.acquire().await.unwrap();
                require_tables(
                    &postgres_tables(&mut conn).await.unwrap(),
                    all,
                    "PostgreSQL",
                )
                .unwrap();
            }
            TestPool::Sqlite(pool) => {
                let mut main = pool.acquire().await.unwrap();
                require_tables(
                    &sqlite_tables(&mut main).await.unwrap(),
                    // Store::migrate adds these SQLite-only tables after the
                    // raw SqliteStorage migration used by postgres_to_sqlite.
                    // They have no source rows in the PostgreSQL snapshot.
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
                        .filename(evals_file.unwrap())
                        .read_only(true),
                )
                .await
                .unwrap();
                require_tables(
                    &sqlite_tables(&mut evals).await.unwrap(),
                    EVAL_LEDGER_TABLES.iter().copied(),
                    "evals.sqlite",
                )
                .unwrap();
            }
        }
    }

    #[tokio::test]
    async fn copy_contract_covers_the_complete_migrated_schema() {
        use super::super::Store;
        let dir = tempfile::tempdir().unwrap();
        let url = format!("sqlite://{}", dir.path().join("state.sqlite").display());
        let store = Store::connect(&url, dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        copy_schema_contract(&store, Some(&dir.path().join("evals.sqlite"))).await;
        store.close_for_test().await;
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    #[allow(clippy::too_many_lines)] // Keep the source, failure cases and copied ledger checks together.
    async fn postgres_copy_contract_preserves_evals_and_cleans_up_failures() {
        use super::super::{
            Store,
            eval_facts::{
                EVAL_DAY_MS, EvalFact, EvalLane, EvalSessionRollupBudget, EvalsMode, Family,
            },
        };
        use serde_json::json;

        let source_url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
        let dir = tempfile::tempdir().unwrap();
        let artifact_dir = dir.path().join("artifacts");
        let source = Store::connect(&source_url, artifact_dir.clone())
            .await
            .unwrap();
        source.migrate().await.unwrap();
        copy_schema_contract(&source, None).await;

        source.set_evals_mode(EvalsMode::Monitor);
        let mut fact = EvalFact::new(
            Family::PromptFootprint,
            EvalLane::Capture,
            42,
            &("sess-ledger", "session_preamble", 42),
        )
        .unwrap();
        fact.envelope.session_id = Some("sess-ledger".into());
        fact.envelope.session_created_at_ms = Some(40);
        fact.dims
            .insert("component".into(), json!("session_preamble"));
        fact.measures.insert("bytes".into(), 5_000_000_000);
        source
            .insert_eval_facts(std::slice::from_ref(&fact))
            .await
            .unwrap();
        assert!(
            source
                .upsert_eval_session_rollups_for_day(
                    Family::PromptFootprint,
                    0,
                    &mut EvalSessionRollupBudget::default()
                )
                .await
                .unwrap()
        );
        source
            .seal_eval_session_rollup_days_before(EVAL_DAY_MS)
            .await
            .unwrap();
        source
            .mark_eval_rollup_dirty(Family::Turn, EVAL_DAY_MS)
            .await
            .unwrap();
        let key = source.eval_user_text_hmac_key().await.unwrap();

        let main = dir.path().join("state.sqlite");
        let evals = dir.path().join("evals.sqlite");
        let url = format!("sqlite://{}", main.display());
        std::fs::write(&evals, b"existing ledger").unwrap();
        assert!(
            postgres_to_sqlite(&source_url, &url, artifact_dir.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("refusing to overwrite")
        );
        assert_eq!(std::fs::read(&evals).unwrap(), b"existing ledger");
        assert!(!main.exists());
        std::fs::remove_file(&evals).unwrap();

        source
            .execute_for_test("CREATE TABLE copy_fixture_unexpected (id INTEGER)")
            .await
            .unwrap();
        assert!(
            postgres_to_sqlite(&source_url, &url, artifact_dir.clone())
                .await
                .unwrap_err()
                .to_string()
                .contains("table set does not match")
        );
        for path in [&main, &evals] {
            for suffix in ["", "-wal", "-shm"] {
                assert!(!sidecar(path, suffix).exists());
            }
        }
        source
            .execute_for_test("DROP TABLE copy_fixture_unexpected")
            .await
            .unwrap();

        let report = postgres_to_sqlite(&source_url, &url, artifact_dir.clone())
            .await
            .unwrap();
        assert_eq!(report.tables["eval_facts"], 1);
        assert_eq!(report.tables["eval_meta"], 2);
        assert_eq!(report.tables["eval_rollup_dirty"], 2);
        assert_eq!(report.tables["eval_session_rollup_dirty"], 1);
        assert_eq!(report.tables["eval_rollups_session_daily"], 1);
        assert_eq!(report.tables["eval_session_rollup_days"], 1);
        assert_eq!(report.integrity_check, "ok");

        let target = Store::connect(&url, artifact_dir).await.unwrap();
        target.migrate().await.unwrap();
        copy_schema_contract(&target, Some(&evals)).await;
        assert_eq!(
            target.retained_session_ids().await.unwrap(),
            ["sess-ledger"]
        );
        target.set_evals_mode(EvalsMode::Monitor);
        assert_eq!(target.eval_user_text_hmac_key().await.unwrap(), key);
        assert_eq!(
            target
                .insert_eval_facts(std::slice::from_ref(&fact))
                .await
                .unwrap(),
            0
        );
        check_copied_eval_fact(&evals).await;
        let mut snapshot = target.begin_eval_read_snapshot().await.unwrap();
        let family = [Family::PromptFootprint];
        let days = target
            .eval_session_rollup_days(&mut snapshot, &family, 0, EVAL_DAY_MS)
            .await
            .unwrap();
        assert!(days[0].sealed);
        let rows = target
            .eval_session_rollup_rows(&mut snapshot, &family, 0, EVAL_DAY_MS, None)
            .await
            .unwrap();
        assert_eq!(rows[0].session_id, "sess-ledger");
        assert_eq!(rows[0].rollup.stats["bytes"].sum, 5_000_000_000);
        drop(snapshot);
        target.close_for_test().await;
    }

    async fn check_copied_eval_fact(evals: &Path) {
        use serde_json::json;
        let mut ledger = SqliteConnection::connect_with(
            &SqliteConnectOptions::new().filename(evals).read_only(true),
        )
        .await
        .unwrap();
        let (dims, measures): (String, String) =
            sql::query_as("SELECT dims, measures FROM eval_facts")
                .fetch_one(&mut ledger)
                .await
                .unwrap();
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&dims).unwrap(),
            json!({"component": "session_preamble"})
        );
        assert_eq!(
            serde_json::from_str::<serde_json::Value>(&measures).unwrap(),
            json!({"bytes": 5_000_000_000_i64})
        );
        ledger.close().await.unwrap();
    }

    #[tokio::test]
    #[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
    async fn postgres_copy_keeps_execution_binding_json_distinct_from_sql_null() {
        let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated database URL");
        let mut source = PgConnection::connect(&url).await.unwrap();
        let mut destination = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        sql::query("CREATE TEMP TABLE sample (id INTEGER, execution_binding JSONB)")
            .execute(&mut source)
            .await
            .unwrap();
        sql::query("CREATE TABLE sample (id INTEGER, execution_binding TEXT CHECK (execution_binding IS NULL OR json_valid(execution_binding)))")
            .execute(&mut destination).await.unwrap();
        let records = [
            None,
            Some(serde_json::Value::Null),
            Some(crate::execution_environment::fixture().record().clone()),
            Some(serde_json::json!({ "schema": 99, "retain": [true, "future"] })),
            Some(serde_json::json!("unknown")),
            Some(serde_json::json!(true)),
            Some(serde_json::json!(42)),
        ];
        for (id, record) in records.iter().enumerate() {
            sql::query("INSERT INTO sample VALUES ($1, $2)")
                .bind(i32::try_from(id).unwrap())
                .bind(record)
                .execute(&mut source)
                .await
                .unwrap();
        }
        let columns = vec!["id".to_owned(), "execution_binding".to_owned()];
        let source_columns = BTreeMap::from([
            (
                "id".into(),
                PgColumn {
                    name: "id".into(),
                    data_type: "integer".into(),
                },
            ),
            (
                "execution_binding".into(),
                PgColumn {
                    name: "execution_binding".into(),
                    data_type: "jsonb".into(),
                },
            ),
        ]);
        let projections = columns
            .iter()
            .map(|name| postgres_projection(name, &source_columns).unwrap())
            .collect::<Vec<_>>()
            .join(", ");
        let rows: Vec<String> = sql::query_scalar(&format!(
            "SELECT row_to_json(projected)::text FROM (SELECT {projections} FROM sample) AS projected"
        )).fetch_all(&mut source).await.unwrap();
        for row in rows {
            sql::query(&sqlite_insert_sql("sample", &columns, &BTreeSet::new()).unwrap())
                .bind(row)
                .execute(&mut destination)
                .await
                .unwrap();
        }
        let copied: Vec<Option<serde_json::Value>> =
            sql::query_scalar("SELECT execution_binding FROM sample ORDER BY id")
                .fetch_all(&mut destination)
                .await
                .unwrap();
        assert_eq!(copied, records);
    }

    #[test]
    fn timestamp_columns_map_to_millisecond_destinations() {
        let source = BTreeMap::from([
            (
                "created_at".to_owned(),
                PgColumn {
                    name: "created_at".to_owned(),
                    data_type: "timestamp with time zone".to_owned(),
                },
            ),
            (
                "fire_at_ms".to_owned(),
                PgColumn {
                    name: "fire_at_ms".to_owned(),
                    data_type: "bigint".to_owned(),
                },
            ),
        ]);
        assert!(
            postgres_projection("created_at_ms", &source)
                .unwrap()
                .contains("extract(epoch FROM \"created_at\") * 1000")
        );
        assert_eq!(
            postgres_projection("fire_at_ms", &source).unwrap(),
            "\"fire_at_ms\" AS \"fire_at_ms\""
        );
        ensure_column_contract(
            "scheduled_wakeups",
            &source,
            &["created_at_ms".to_owned(), "fire_at_ms".to_owned()],
        )
        .unwrap();
    }

    #[test]
    fn column_contract_rejects_an_unmapped_source_column() {
        let source = BTreeMap::from([
            (
                "id".to_owned(),
                PgColumn {
                    name: "id".to_owned(),
                    data_type: "text".to_owned(),
                },
            ),
            (
                "legacy".to_owned(),
                PgColumn {
                    name: "legacy".to_owned(),
                    data_type: "text".to_owned(),
                },
            ),
        ]);
        let error = ensure_column_contract("sample", &source, &["id".to_owned()]).unwrap_err();
        assert!(error.to_string().contains("legacy"));
    }

    #[test]
    fn audit_detail_keeps_its_legacy_sqlite_column_name() {
        let source = BTreeMap::from([(
            "detail".to_owned(),
            PgColumn {
                name: "detail".to_owned(),
                data_type: "jsonb".to_owned(),
            },
        )]);
        ensure_column_contract("auth_audit_events", &source, &["detail_json".to_owned()]).unwrap();
        assert_eq!(
            postgres_projection("detail_json", &source).unwrap(),
            "\"detail\"::text AS \"detail_json\""
        );
    }

    #[tokio::test]
    async fn sqlite_json_insert_preserves_scalars_objects_and_nulls() {
        let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        sql::query(
            "CREATE TABLE sample (id INTEGER, enabled INTEGER, payload TEXT CHECK(json_valid(payload)), optional TEXT)",
        )
        .execute(&mut connection)
        .await
        .unwrap();
        let columns = vec![
            "id".to_owned(),
            "enabled".to_owned(),
            "payload".to_owned(),
            "optional".to_owned(),
        ];
        sql::query(&sqlite_insert_sql("sample", &columns, &BTreeSet::new()).unwrap())
            .bind(r#"{"id":7,"enabled":true,"payload":{"answer":42},"optional":null}"#)
            .execute(&mut connection)
            .await
            .unwrap();
        let row = sql::query("SELECT id, enabled, payload, optional FROM sample")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert_eq!(row.get::<i64, _>("id"), 7);
        assert_eq!(row.get::<i64, _>("enabled"), 1);
        assert_eq!(row.get::<String, _>("payload"), r#"{"answer":42}"#);
        assert_eq!(row.get::<Option<String>, _>("optional"), None);
    }

    /// PostgreSQL `bytea` (HTML widget sources) travels as hex and lands as
    /// the same SQLite BLOB, NULL included.
    #[tokio::test]
    async fn sqlite_blob_columns_decode_hex_transport() {
        let mut connection = SqliteConnection::connect("sqlite::memory:").await.unwrap();
        sql::query("CREATE TABLE sample (id INTEGER, html BLOB NOT NULL, frame_css BLOB)")
            .execute(&mut connection)
            .await
            .unwrap();
        let columns = vec!["id".to_owned(), "html".to_owned(), "frame_css".to_owned()];
        let source = BTreeMap::from([(
            "html".to_owned(),
            PgColumn {
                name: "html".to_owned(),
                data_type: "bytea".to_owned(),
            },
        )]);
        assert_eq!(
            postgres_projection("html", &source).unwrap(),
            "encode(\"html\", 'hex') AS \"html\""
        );
        let blobs = BTreeSet::from(["html", "frame_css"]);
        sql::query(&sqlite_insert_sql("sample", &columns, &blobs).unwrap())
            .bind(r#"{"id":1,"html":"3c2100ff","frame_css":null}"#)
            .execute(&mut connection)
            .await
            .unwrap();
        let row = sql::query("SELECT html, frame_css FROM sample")
            .fetch_one(&mut connection)
            .await
            .unwrap();
        assert_eq!(row.get::<Vec<u8>, _>("html"), vec![0x3c, 0x21, 0x00, 0xff]);
        assert_eq!(row.get::<Option<Vec<u8>>, _>("frame_css"), None);
    }
}
