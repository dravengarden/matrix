//! The uninstall journal and session deletion share one actual DB transaction.
//! The macro keeps the state machine/SQL identical across both storage backends;
//! only transaction durability and existing session timestamp columns differ.

use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::plugin_operation::resolution::{
    MAX_RESOLUTION_BYTES, ResolutionIntent, ResolutionPermit, ResolutionReceipt,
};
use crate::plugin_operation::{
    Change, MAX_INTENT_BYTES, MAX_OPERATIONS, Operation, Phase, Problem, UninstallIntent,
};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, ensure};
use sha2::Digest as _;

// The overview uses the same terminal set as the durable journal, not
// a separate notion of success. Keep the bounded read and saturation count
// on the exact same predicate.
macro_rules! unresolved_where {
    () => {
        " WHERE service_id = $1 AND phase NOT IN ('completed', 'compensated', 'aborted')"
    };
}

const UNRESOLVED_OVERVIEW_SQL: &str = concat!(
    "SELECT * FROM plugin_uninstall_operations",
    unresolved_where!(),
    " ORDER BY updated_at_ms DESC, created_at_ms DESC, operation_id DESC LIMIT $2"
);
const RECENT_OVERVIEW_SQL: &str = "SELECT * FROM plugin_uninstall_operations WHERE service_id = $1 \
     ORDER BY updated_at_ms DESC, created_at_ms DESC, operation_id DESC LIMIT $2";

/// Read-only, bounded operation timeline selection. Unlike the attention
/// view, paging is by immutable creation identity, never last update.
#[derive(Debug, Clone)]
pub struct PluginOperationPage {
    pub machines: Option<std::collections::BTreeSet<String>>,
    pub plugins: Option<std::collections::BTreeSet<String>>,
    pub from_ms: i64,
    pub to_ms: i64,
    pub after: Option<(i64, String)>,
    /// The other journal may contain the same immutable pair. Include that
    /// pair only when its kind follows the cursor's kind in the merge.
    pub include_equal: bool,
    pub limit: usize,
}

impl PluginOperationPage {
    pub(super) fn csv(values: Option<&std::collections::BTreeSet<String>>) -> Option<String> {
        values.map(|values| {
            format!(
                ",{},",
                values
                    .iter()
                    .map(String::as_str)
                    .collect::<Vec<_>>()
                    .join(",")
            )
        })
    }

    pub(super) fn sql(table: &str, contains: &str, collation: &str) -> String {
        // All interpolated arguments are static backend/journal identifiers.
        // Selection values are bound, including the complete CSV sets.
        format!(
            "SELECT * FROM {table} WHERE service_id = $1
             AND (CAST($2 AS TEXT) IS NULL OR {contains}($2, ',' || machine_id || ',') > 0)
             AND (CAST($3 AS TEXT) IS NULL OR {contains}($3, ',' || plugin_id || ',') > 0)
             AND created_at_ms >= $4 AND created_at_ms <= $5
             AND (CAST($6 AS BIGINT) IS NULL
               OR (created_at_ms, operation_id COLLATE {collation}) < ($6, $7)
               OR ($8 AND (created_at_ms, operation_id COLLATE {collation}) = ($6, $7)))
             ORDER BY created_at_ms DESC, operation_id COLLATE {collation} DESC LIMIT $9"
        )
    }
}

#[derive(sqlx::FromRow, serde::Deserialize)]
pub(super) struct ResolutionRecord {
    operation_id: String,
    resolution_id: String,
    intent: String,
    intent_sha256: String,
    resolved_at_ms: i64,
}

impl ResolutionRecord {
    pub(super) fn decode(self) -> Result<ResolutionReceipt> {
        ensure!(
            self.intent.len() <= MAX_RESOLUTION_BYTES
                && self.intent_sha256
                    == format!("{:x}", sha2::Sha256::digest(self.intent.as_bytes())),
            "resolution evidence is invalid"
        );
        let intent: ResolutionIntent = serde_json::from_str(&self.intent)
            .map_err(|_| anyhow::anyhow!("invalid resolution intent"))?;
        intent.validate()?;
        ensure!(
            intent.operation_id == self.operation_id
                && intent.resolution_id == self.resolution_id
                && self.resolved_at_ms > 0,
            "resolution identity is invalid"
        );
        Ok(ResolutionReceipt {
            intent,
            resolved_at_ms: self.resolved_at_ms,
        })
    }
}

#[derive(sqlx::FromRow, serde::Deserialize)]
pub(super) struct Record {
    operation_id: String,
    service_id: String,
    machine_id: String,
    plugin_id: String,
    intent: String,
    intent_sha256: String,
    phase: String,
    problem: Option<String>,
    cause: Option<String>,
    attention_from: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Record {
    pub(super) fn decode(self) -> Result<Operation> {
        ensure!(
            self.intent.len() <= MAX_INTENT_BYTES,
            "uninstall intent exceeds its budget"
        );
        ensure!(
            self.intent_sha256 == format!("{:x}", sha2::Sha256::digest(self.intent.as_bytes())),
            "uninstall intent digest mismatch"
        );
        let intent: UninstallIntent = serde_json::from_str(&self.intent)
            .map_err(|_| anyhow::anyhow!("invalid persisted uninstall intent"))?;
        intent.validate()?;
        ensure!(
            intent.operation_id == self.operation_id
                && intent.service_id == self.service_id
                && intent.machine_id == self.machine_id
                && intent.plugin_id == self.plugin_id,
            "uninstall journal identity mismatch"
        );
        let phase = serde_json::from_value(serde_json::Value::String(self.phase))
            .map_err(|_| anyhow::anyhow!("invalid uninstall journal phase"))?;
        let problem = self
            .problem
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid uninstall journal problem"))?;
        let attention_from = self
            .attention_from
            .map(|value| serde_json::from_value(serde_json::Value::String(value)))
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid uninstall interruption phase"))?;
        let cause = self
            .cause
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid uninstall primary failure"))?;
        Ok(Operation {
            intent,
            phase,
            problem,
            cause,
            attention_from,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

/// A refusal established before the uninstall intent INSERT. No Machine
/// effect or durable operation can have originated from this attempt.
#[derive(Debug)]
pub struct UninstallPreEffectRefusal(pub String);
impl std::fmt::Display for UninstallPreEffectRefusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}
impl std::error::Error for UninstallPreEffectRefusal {}

fn pre_intent_refusal(error: anyhow::Error) -> anyhow::Error {
    // Every failure before COMMIT is known not to have durably created this
    // intent: the uncommitted transaction rolls back, even on connection loss.
    if error.is::<UninstallPreEffectRefusal>() {
        error
    } else {
        UninstallPreEffectRefusal(error.to_string()).into()
    }
}

impl Store {
    /// `(machine_id, plugin_id)` whose uninstall saga has not finished; its
    /// compensation may still reactivate the removed generation.
    pub async fn unfinished_plugin_uninstalls(&self) -> Result<Vec<(String, String)>> {
        dispatch!(self, unfinished_plugin_uninstalls())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn begin_plugin_uninstall(&self, intent: &UninstallIntent) -> Result<()> {
        self.begin_plugin_uninstall_inner(intent, false).await
    }

    pub async fn begin_checked_plugin_uninstall(&self, intent: &UninstallIntent) -> Result<()> {
        self.begin_plugin_uninstall_inner(intent, true).await
    }

    async fn begin_plugin_uninstall_inner(
        &self,
        intent: &UninstallIntent,
        check_impact: bool,
    ) -> Result<()> {
        let document = (|| -> Result<String> {
            intent.validate()?;
            ensure!(
                intent.expires_at_ms >= chrono::Utc::now().timestamp_millis(),
                "uninstall approval expired"
            );
            let document = serde_json::to_string(intent)?;
            ensure!(
                document.len() <= MAX_INTENT_BYTES,
                "uninstall intent exceeds its budget"
            );
            Ok(document)
        })()
        .map_err(pre_intent_refusal)?;
        dispatch!(
            self,
            begin_plugin_uninstall(intent, &document, check_impact)
        )
    }

    pub async fn plugin_uninstall_operation(&self, id: &str) -> Result<Option<Operation>> {
        dispatch!(self, plugin_uninstall_operation(id))
    }

    /// Newest unresolved attempts across this Service, independently of recent history.
    pub async fn unresolved_plugin_uninstall_operations(
        &self,
        service: &str,
        limit: usize,
    ) -> Result<Vec<Operation>> {
        dispatch!(
            self,
            overview_plugin_uninstall_operations(
                service,
                i64::try_from(limit.clamp(1, 50))?,
                UNRESOLVED_OVERVIEW_SQL
            )
        )
    }

    pub async fn recent_plugin_uninstall_operations(
        &self,
        service: &str,
        limit: usize,
    ) -> Result<Vec<Operation>> {
        dispatch!(
            self,
            overview_plugin_uninstall_operations(
                service,
                i64::try_from(limit.clamp(1, 50))?,
                RECENT_OVERVIEW_SQL
            )
        )
    }

    pub async fn page_plugin_uninstall_operations(
        &self,
        service: &str,
        page: &PluginOperationPage,
    ) -> Result<Vec<Operation>> {
        dispatch!(self, page_plugin_uninstall_operations(service, page))
    }

    /// Used when the bounded unresolved read is saturated, so the summary
    /// does not silently under-count attention.
    pub async fn unresolved_plugin_uninstall_count(&self, service: &str) -> Result<usize> {
        dispatch!(self, unresolved_plugin_uninstall_count(service))
    }

    pub async fn plugin_uninstall_history(
        &self,
        service: &str,
        machine: &str,
        plugin: &str,
    ) -> Result<Vec<Operation>> {
        dispatch!(self, plugin_uninstall_history(service, machine, plugin))
    }

    /// Before dispatch/HTTP starts. Evidence survives restart, authorization does
    /// not: do not send compensating or forward Machine commands from this scan.
    pub async fn recover_plugin_uninstalls(&self, service: &str) -> Result<Vec<Operation>> {
        dispatch!(self, recover_plugin_uninstalls(service))
    }

    pub async fn advance_plugin_uninstall(
        &self,
        id: &str,
        from: Phase,
        to: Phase,
        problem: Option<Problem>,
    ) -> Result<()> {
        ensure!(
            from.permits(to) && to != Phase::Completed,
            "invalid uninstall transition"
        );
        let change = Change::of(from, to, problem);
        dispatch!(self, advance_plugin_uninstall(id, from, change))
    }

    /// Completion and the exact Service-side deletion are one local commit.
    /// The CAS also serializes with a possibly ambiguous earlier COMMIT.
    pub async fn commit_plugin_uninstall(&self, intent: &UninstallIntent) -> Result<()> {
        dispatch!(self, commit_plugin_uninstall(intent))
    }

    pub async fn plugin_uninstall_resolution(
        &self,
        operation: &str,
    ) -> Result<Option<ResolutionReceipt>> {
        dispatch!(self, plugin_uninstall_resolution(operation))
    }

    /// Only the separately authenticated, finite local resolution can take this
    /// transition. Ordinary phase advancement still cannot leave `NeedsAttention`.
    pub async fn resolve_plugin_uninstall(
        &self,
        permit: &ResolutionPermit,
    ) -> Result<ResolutionReceipt> {
        permit.intent().validate()?;
        ensure!(permit.within_budget(), "resolution approval expired");
        dispatch!(self, resolve_plugin_uninstall(permit, None))
    }

    /// [`Self::resolve_plugin_uninstall`] for a resolution decided on Machine
    /// evidence observed over one connection, bound to its epoch in the same
    /// transaction: the observed epoch must still be the Machine's recorded
    /// current one (its row update serializes with a replacement handshake,
    /// which records its epoch first, and with revocation).
    pub async fn resolve_plugin_uninstall_on_connection(
        &self,
        permit: &ResolutionPermit,
        (machine, epoch): (&str, &str),
    ) -> Result<ResolutionReceipt> {
        permit.intent().validate()?;
        ensure!(permit.within_budget(), "resolution approval expired");
        dispatch!(
            self,
            resolve_plugin_uninstall(permit, Some((machine, epoch)))
        )
    }
}

macro_rules! implement_journal {
    ($backend:ty, $durability:literal, $lock:literal, $delete:literal, $not_deleted:literal, $current:literal, $seal_delete:expr, $clean_opt_in:expr, $contains:literal, $collation:literal) => {
        impl $backend {
            async fn plugin_uninstall_resolution(&self, operation: &str) -> Result<Option<ResolutionReceipt>> {
                sql::query_as::<_, ResolutionRecord>(
                    "SELECT * FROM plugin_uninstall_resolutions WHERE operation_id = $1"
                ).bind(operation).fetch_optional(&self.pool).await?
                    .map(ResolutionRecord::decode).transpose()
            }

            async fn resolve_plugin_uninstall(&self, permit: &ResolutionPermit, connection: Option<(&str, &str)>) -> Result<ResolutionReceipt> {
                let intent = permit.intent();
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                if let Some((machine, epoch)) = connection {
                    // The observed connection's epoch is still the Machine's
                    // recorded current one. The row update takes the Machine
                    // row's write lock, so a replacement handshake or a
                    // revocation commits first (and this refuses) or waits.
                    let current = sql::query($current).bind(machine).bind(epoch).execute(&mut *tx).await?;
                    ensure!(current.rows_affected() == 1, "Machine connection changed; observe it again");
                }
                // Acquire the row/write lock BEFORE reading (also on SQLite).
                // The ordinary executor cannot advance this phase. A late live
                // Prepared -> StoppingSessions CAS loses to this resolution.
                let locked = sql::query(
                    "UPDATE plugin_uninstall_operations SET phase = phase \
                     WHERE operation_id = $1 AND phase = 'needs_attention'"
                ).bind(&intent.operation_id).execute(&mut *tx).await?;
                ensure!(locked.rows_affected() == 1, "resolution phase changed");
                let before = sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_uninstall_operations WHERE operation_id = $1"
                ).bind(&intent.operation_id).fetch_one(&mut *tx).await?.decode()?;
                ensure!(intent.matches(&before)?, "resolution evidence changed");
                ensure!(permit.within_budget(), "resolution approval expired while waiting");
                let document = serde_json::to_string(intent)?;
                ensure!(document.len() <= MAX_RESOLUTION_BYTES, "resolution evidence exceeds budget");
                let now = chrono::Utc::now().timestamp_millis();
                sql::query(
                    "INSERT INTO plugin_uninstall_resolutions \
                     (operation_id, resolution_id, intent, intent_sha256, resolved_at_ms) VALUES ($1, $2, $3, $4, $5)"
                ).bind(&intent.operation_id).bind(&intent.resolution_id).bind(&document)
                    .bind(format!("{:x}", sha2::Sha256::digest(document.as_bytes())))
                    .bind(now).execute(&mut *tx).await?;
                let changed = sql::query(
                    "UPDATE plugin_uninstall_operations SET phase = $3, updated_at_ms = $2 WHERE operation_id = $1"
                ).bind(&intent.operation_id).bind(now).bind(intent.action.terminal_phase().as_str())
                    .execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "resolution completion was not persisted");
                // No session UPDATE, Machine RPC, auth mutation or credential
                // projection occurs here. Keep the original cause and intent.
                ensure!(permit.within_budget(), "resolution approval expired before commit");
                sql::commit(tx).await.context("committing no-effect uninstall resolution")?;
                Ok(ResolutionReceipt { intent: intent.clone(), resolved_at_ms: now })
            }

            async fn begin_plugin_uninstall(&self, intent: &UninstallIntent, document: &str, check_impact: bool) -> Result<()> {
                let tx = async {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let advances: Vec<(serde_json::Value,serde_json::Value)> = sql::query_as("SELECT a.from_agent,a.to_agent FROM session_agent_advances a JOIN sessions s ON s.id=a.session_id WHERE s.machine_id=$1 AND a.phase NOT IN ('committed','aborted')").bind(&intent.machine_id).fetch_all(&mut *tx).await?;
                if advances.iter().any(|(from,to)| from["provider"]==intent.plugin_id || to["provider"]==intent.plugin_id) {
                    return Err(UninstallPreEffectRefusal("Session agent advance pending".into()).into());
                }
                if check_impact {
                    let mut ids: Vec<String> = sql::query_scalar(concat!("SELECT id FROM sessions WHERE machine_id=$1 AND provider=$2 AND ", $not_deleted)).bind(&intent.machine_id).bind(&intent.plugin_id).fetch_all(&mut *tx).await?;
                    ids.sort();
                    if ids != intent.session_ids {
                        return Err(UninstallPreEffectRefusal("Uninstall impact changed; refresh the plan".into()).into());
                    }
                }

                let now = chrono::Utc::now().timestamp_millis();
                let inserted = sql::query(
                    "INSERT INTO plugin_uninstall_operations \
                     (operation_id, service_id, machine_id, plugin_id, intent, intent_sha256, phase, created_at_ms, updated_at_ms) \
                     SELECT $1, $2, $3, $4, $5, $6, 'prepared', $7, $7 \
                     WHERE (SELECT COUNT(*) FROM plugin_uninstall_operations \
                         WHERE phase NOT IN ('completed', 'compensated', 'aborted')) < $8 \
                       AND NOT EXISTS (SELECT 1 FROM plugin_install_operations \
                         WHERE machine_id = $3 AND plugin_id = $4 \
                           AND phase NOT IN ('completed', 'authentication_pending', 'aborted') \
                           AND NOT EXISTS (SELECT 1 FROM plugin_install_staging_resolutions \
                             WHERE plugin_install_staging_resolutions.operation_id = plugin_install_operations.operation_id))",
                )
                .bind(&intent.operation_id).bind(&intent.service_id).bind(&intent.machine_id).bind(&intent.plugin_id)
                .bind(document).bind(format!("{:x}", sha2::Sha256::digest(document.as_bytes())))
                .bind(now).bind(MAX_OPERATIONS).execute(&mut *tx).await?;
                ensure!(inserted.rows_affected() == 1, "uninstall journal capacity exhausted; retained evidence requires review");
                Ok(tx)
                }.await.map_err(pre_intent_refusal)?;
                // Only COMMIT can leave an ambiguous durable outcome.
                sql::commit(tx).await.context("committing uninstall intent")
            }

            async fn plugin_uninstall_operation(&self, id: &str) -> Result<Option<Operation>> {
                sql::query_as::<_, Record>("SELECT * FROM plugin_uninstall_operations WHERE operation_id = $1")
                    .bind(id).fetch_optional(&self.pool).await?.map(Record::decode).transpose()
            }

            async fn overview_plugin_uninstall_operations(&self, service: &str, limit: i64, sql: &str) -> Result<Vec<Operation>> {
                sql::query_as::<_, Record>(sql)
                    .bind(service).bind(limit).fetch_all(&self.pool).await?
                    .into_iter().map(Record::decode).collect()
            }

            async fn page_plugin_uninstall_operations(&self, service: &str, page: &PluginOperationPage) -> Result<Vec<Operation>> {
                let sql = PluginOperationPage::sql("plugin_uninstall_operations", $contains, $collation);
                sql::query_as::<_, Record>(&sql)
                    .bind(service)
                    .bind(PluginOperationPage::csv(page.machines.as_ref()))
                    .bind(PluginOperationPage::csv(page.plugins.as_ref()))
                    .bind(page.from_ms).bind(page.to_ms)
                    .bind(page.after.as_ref().map(|key| key.0))
                    .bind(page.after.as_ref().map(|key| key.1.as_str()))
                    .bind(page.include_equal).bind(i64::try_from(page.limit.clamp(1,51))?)
                    .fetch_all(&self.pool).await?.into_iter().map(Record::decode).collect()
            }

            async fn unresolved_plugin_uninstall_count(&self, service: &str) -> Result<usize> {
                let count: i64 = sql::query_scalar(concat!("SELECT COUNT(*) FROM plugin_uninstall_operations", unresolved_where!()))
                    .bind(service).fetch_one(&self.pool).await?;
                Ok(usize::try_from(count)?)
            }

            async fn plugin_uninstall_history(&self, service: &str, machine: &str, plugin: &str) -> Result<Vec<Operation>> {
                sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_uninstall_operations WHERE service_id = $1 AND machine_id = $2 AND plugin_id = $3 \
                     ORDER BY created_at_ms DESC, operation_id DESC LIMIT 32",
                ).bind(service).bind(machine).bind(plugin).fetch_all(&self.pool).await?
                    .into_iter().map(Record::decode).collect()
            }

            async fn recover_plugin_uninstalls(&self, service: &str) -> Result<Vec<Operation>> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let rows = sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_uninstall_operations WHERE phase NOT IN ('completed', 'compensated', 'aborted') LIMIT 4097",
                ).fetch_all(&mut *tx).await?;
                ensure!(rows.len() <= usize::try_from(MAX_OPERATIONS)?, "uninstall recovery budget exceeded");
                let mut operations = rows.into_iter().map(Record::decode).collect::<Result<Vec<_>>>()?;
                ensure!(operations.iter().all(|op| op.intent.service_id == service), "unfinished uninstall belongs to another Service");
                let now = chrono::Utc::now().timestamp_millis();
                sql::query(
                    "UPDATE plugin_uninstall_operations SET attention_from = phase, phase = 'needs_attention', problem = $1, updated_at_ms = $2 \
                     WHERE phase NOT IN ('completed', 'compensated', 'aborted', 'needs_attention')",
                ).bind(serde_json::to_string(&Problem::Interrupted)?).bind(now).execute(&mut *tx).await?;
                for op in &mut operations {
                    *op = op.clone().interrupted(now);
                }
                sql::commit(tx).await?;
                Ok(operations)
            }

            async fn advance_plugin_uninstall(&self, id: &str, from: Phase, change: Change) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let changed = sql::query(
                    "UPDATE plugin_uninstall_operations SET attention_from = COALESCE($6, attention_from), \
                     cause = CASE WHEN $7 THEN $4 ELSE cause END, phase = $3, problem = $4, updated_at_ms = $5 \
                     WHERE operation_id = $1 AND phase = $2",
                ).bind(id).bind(from.as_str()).bind(change.phase.as_str())
                    .bind(change.problem.map(|p| serde_json::to_string(&p)).transpose()?)
                    .bind(chrono::Utc::now().timestamp_millis())
                    .bind(change.attention_from.map(Phase::as_str)).bind(change.names_cause).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "uninstall phase changed; reconcile the same operation");
                sql::commit(tx).await.context("committing uninstall progress")
            }

            async fn commit_plugin_uninstall(&self, intent: &UninstallIntent) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                // Take the write lock before reading the saved intent. It also
                // makes a concurrent compensation lose against a committed delete.
                let changed = sql::query(
                    "UPDATE plugin_uninstall_operations SET phase = 'completed', problem = NULL, updated_at_ms = $2 \
                     WHERE operation_id = $1 AND phase = 'machine_uninstalled'",
                ).bind(&intent.operation_id).bind(chrono::Utc::now().timestamp_millis()).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "uninstall completion precondition changed");
                let saved = sql::query_as::<_, Record>("SELECT * FROM plugin_uninstall_operations WHERE operation_id = $1")
                    .bind(&intent.operation_id).fetch_one(&mut *tx).await?.decode()?;
                ensure!(&saved.intent == intent, "uninstall intent changed before commit");
                let now = chrono::Utc::now().timestamp_millis();
                for session in &intent.session_ids {
                    let changed = sql::query($delete).bind(session).bind(now).bind(intent.purge_after_ms)
                        .bind(&intent.machine_id).bind(&intent.plugin_id).execute(&mut *tx).await?;
                    ensure!(changed.rows_affected() == 1, "uninstall session identity or deletion state changed");
                    ($seal_delete)(&mut tx, session, now).await?;
                    ($clean_opt_in)(&mut tx, session).await?;
                }
                sql::query("UPDATE session_agents SET uninstalled_at_ms=$3 WHERE state='retired' AND provider=$2 AND session_id IN (SELECT id FROM sessions WHERE machine_id=$1)")
                    .bind(&intent.machine_id).bind(&intent.plugin_id).bind(now).execute(&mut *tx).await?;
                sql::commit(tx).await.context("committing uninstall and session deletion")
            }
        }
    };
}

implement_journal!(
    PostgresStorage,
    "SET LOCAL synchronous_commit = on",
    "LOCK TABLE plugin_uninstall_operations, plugin_install_operations, plugin_install_staging_resolutions IN SHARE ROW EXCLUSIVE MODE",
    "UPDATE sessions SET deleted_at = to_timestamp($2::bigint::double precision / 1000), purge_after_at = to_timestamp($3::bigint::double precision / 1000), \
     status = CASE WHEN status IN ('starting','running','busy') THEN 'exited' ELSE status END \
     WHERE id = $1 AND machine_id = $4 AND provider = $5 AND deleted_at IS NULL",
    "deleted_at IS NULL",
    "UPDATE machines SET id = id WHERE id = $1 AND connection_epoch = $2 AND revoked_at IS NULL",
    |tx, session, _now| crate::store::session_lineage::seal_lineage_on_delete_pg(tx, session),
    |tx, session| crate::store::preferences::session_supervisor::remove_session_opt_in_pg(
        tx, session
    ),
    "strpos",
    r#""C""#
);
implement_journal!(
    SqliteStorage,
    "SELECT 1",
    // Reserve the WAL writer before any journal SELECT, even for an empty
    // table. Upgrading a deferred read transaction can fail immediately with
    // SQLITE_BUSY/BUSY_SNAPSHOT instead of honoring busy_timeout when startup
    // sweepers write concurrently. This statement changes no rows.
    "UPDATE plugin_uninstall_operations SET phase = phase WHERE 0",
    "UPDATE sessions SET deleted_at_ms = $2, purge_after_at_ms = $3, \
     status = CASE WHEN status IN ('starting','running','busy') THEN 'exited' ELSE status END \
     WHERE id = $1 AND machine_id = $4 AND provider = $5 AND deleted_at_ms IS NULL",
    "deleted_at_ms IS NULL",
    "UPDATE machines SET id = id WHERE id = $1 AND connection_epoch = $2 AND revoked_at_ms IS NULL",
    |tx, session, now| crate::store::session_lineage::seal_lineage_on_delete_sqlite(
        tx, session, now
    ),
    |tx, session| crate::store::preferences::session_supervisor::remove_session_opt_in_sqlite(
        tx, session
    ),
    "instr",
    "BINARY"
);

impl PostgresStorage {
    async fn unfinished_plugin_uninstalls(&self) -> Result<Vec<(String, String)>> {
        sql::query_as(
            "SELECT DISTINCT machine_id, plugin_id FROM plugin_uninstall_operations \
             WHERE phase NOT IN ('completed', 'compensated', 'aborted')",
        )
        .fetch_all(&self.pool)
        .await
        .context("list unfinished Plugin uninstalls")
    }
}

impl SqliteStorage {
    async fn unfinished_plugin_uninstalls(&self) -> Result<Vec<(String, String)>> {
        sql::query_as(
            "SELECT DISTINCT machine_id, plugin_id FROM plugin_uninstall_operations \
             WHERE phase NOT IN ('completed', 'compensated', 'aborted')",
        )
        .fetch_all(&self.pool)
        .await
        .context("list unfinished SQLite Plugin uninstalls")
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod overview_tests {
    use super::*;

    #[test]
    fn upgrade_overview_terminal_sql_matches_journal() {
        let phases = [
            Phase::Prepared,
            Phase::StoppingSessions,
            Phase::Uninstalling,
            Phase::MachineUninstalled,
            Phase::RestoringMachine,
            Phase::RestoringSessions,
            Phase::Completed,
            Phase::Compensated,
            Phase::Aborted,
            Phase::NeedsAttention,
        ];
        let expected = phases
            .into_iter()
            .filter(|phase| phase.terminal())
            .map(Phase::as_str)
            .collect::<std::collections::BTreeSet<_>>();
        let excluded = UNRESOLVED_OVERVIEW_SQL
            .split_once("phase NOT IN (")
            .unwrap()
            .1
            .split_once(')')
            .unwrap()
            .0
            .split(", ")
            .map(|phase| phase.trim_matches('\''))
            .collect::<std::collections::BTreeSet<_>>();
        assert_eq!(excluded, expected);
    }

    async fn seed_overview_operations(store: &Store) {
        use crate::plugin_operation::fixture;
        store.migrate().await.unwrap();
        for index in 0..53 {
            let mut intent = fixture(&format!("overview-{index:02}"));
            intent.plugin_id = format!("overview-{index:02}");
            store.begin_plugin_uninstall(&intent).await.unwrap();
        }
        for (id, phase) in [
            ("overview-aborted", Phase::Aborted),
            ("overview-completed", Phase::Completed),
            ("overview-compensated", Phase::Compensated),
        ] {
            let mut intent = fixture(id);
            intent.plugin_id = id.into();
            store.begin_plugin_uninstall(&intent).await.unwrap();
            if phase == Phase::Aborted {
                store
                    .advance_plugin_uninstall(
                        &intent.operation_id,
                        Phase::Prepared,
                        phase,
                        Some(Problem::PreconditionsChanged),
                    )
                    .await
                    .unwrap();
                continue;
            }
            for (from, to) in [
                (Phase::Prepared, Phase::StoppingSessions),
                (Phase::StoppingSessions, Phase::Uninstalling),
                (Phase::Uninstalling, Phase::MachineUninstalled),
            ] {
                store
                    .advance_plugin_uninstall(&intent.operation_id, from, to, None)
                    .await
                    .unwrap();
            }
            if phase == Phase::Completed {
                store.commit_plugin_uninstall(&intent).await.unwrap();
            } else {
                for (from, to) in [
                    (Phase::MachineUninstalled, Phase::RestoringMachine),
                    (Phase::RestoringMachine, Phase::RestoringSessions),
                    (Phase::RestoringSessions, Phase::Compensated),
                ] {
                    store
                        .advance_plugin_uninstall(&intent.operation_id, from, to, None)
                        .await
                        .unwrap();
                }
            }
        }
        let mut foreign = fixture("overview-other-service");
        foreign.service_id = "other-service".into();
        foreign.plugin_id = "other-slot".into();
        store.begin_plugin_uninstall(&foreign).await.unwrap();
    }

    async fn query_contract(store: &Store) {
        seed_overview_operations(store).await;
        store
            .execute_for_test(
                "UPDATE plugin_uninstall_operations SET created_at_ms=100, updated_at_ms=200",
            )
            .await
            .unwrap();
        store.execute_for_test("UPDATE plugin_uninstall_operations SET created_at_ms=110 WHERE plugin_id='overview-00'").await.unwrap();
        store.execute_for_test("UPDATE plugin_uninstall_operations SET updated_at_ms=300 WHERE plugin_id='overview-01'").await.unwrap();
        store.execute_for_test("UPDATE plugin_uninstall_operations SET updated_at_ms=400 WHERE phase NOT IN ('prepared')").await.unwrap();
        let unresolved = store
            .unresolved_plugin_uninstall_operations("service-test", usize::MAX)
            .await
            .unwrap();
        assert_eq!(unresolved.len(), 50);
        assert!(
            unresolved
                .iter()
                .all(|op| !op.phase.terminal() && op.intent.service_id == "service-test")
        );
        assert_eq!(unresolved[0].intent.plugin_id, "overview-01");
        assert_eq!(unresolved[1].intent.plugin_id, "overview-00");
        assert_eq!(unresolved[2].intent.plugin_id, "overview-52");
        assert_eq!(
            store
                .unresolved_plugin_uninstall_count("service-test")
                .await
                .unwrap(),
            53
        );
        assert_eq!(
            store
                .unresolved_plugin_uninstall_operations("service-test", 0)
                .await
                .unwrap()
                .len(),
            1
        );
        let recent = store
            .recent_plugin_uninstall_operations("service-test", 3)
            .await
            .unwrap();
        assert_eq!(recent.len(), 3);
        assert!(recent.iter().all(|op| op.phase.terminal()));
        assert!(recent.iter().any(|op| op.phase == Phase::Compensated));
        assert_eq!(
            store
                .recent_plugin_uninstall_operations("other-service", 50)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .recent_plugin_uninstall_operations("service-test", 0)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .recent_plugin_uninstall_operations("service-test", 100)
                .await
                .unwrap()
                .len(),
            50
        );
        page_contract(store, &recent[0].intent.machine_id).await;
    }

    async fn page_contract(store: &Store, machine_id: &str) {
        // Both backends select the immutable page and exact CSV targets in
        // SQL, BEFORE LIMIT. Newer updates cannot move an unseen operation.
        let mut page = PluginOperationPage {
            machines: Some(std::collections::BTreeSet::from([machine_id.to_owned()])),
            plugins: Some(std::collections::BTreeSet::from([
                "overview-00".into(),
                "overview-01".into(),
                "overview-52".into(),
            ])),
            from_ms: 100,
            to_ms: 110,
            after: None,
            include_equal: false,
            limit: 1,
        };
        let first = store
            .page_plugin_uninstall_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(first[0].intent.plugin_id, "overview-00");
        page.after = Some((first[0].created_at_ms, first[0].intent.operation_id.clone()));
        let second = store
            .page_plugin_uninstall_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(second[0].intent.plugin_id, "overview-52");
        page.after = Some((
            second[0].created_at_ms,
            second[0].intent.operation_id.clone(),
        ));
        let third = store
            .page_plugin_uninstall_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(third[0].intent.plugin_id, "overview-01");
        page.after = Some((third[0].created_at_ms, third[0].intent.operation_id.clone()));
        assert!(
            store
                .page_plugin_uninstall_operations("service-test", &page)
                .await
                .unwrap()
                .is_empty()
        );
        page.after = None;
        page.from_ms = 101;
        page.to_ms = 109;
        assert!(
            store
                .page_plugin_uninstall_operations("service-test", &page)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .page_plugin_uninstall_operations("other-service", &page)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[tokio::test]
    async fn sqlite_upgrade_overview_queries() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        query_contract(&store).await;
    }

    #[tokio::test]
    #[ignore = "requires isolated PostgreSQL fixture: just test-postgres"]
    async fn postgres_upgrade_overview_queries() {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect(
            &std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture"),
            root.path().join("artifacts"),
        )
        .await
        .unwrap();
        query_contract(&store).await;
    }
}
