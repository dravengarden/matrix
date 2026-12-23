//! Durable Service installation attempts. SQL and transition rules are shared
//! by `PostgreSQL` and `SQLite`; an existing operation ID never grants execution.

use super::plugin_operations::PluginOperationPage;
use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::machine_protocol::plugin_install::{InstallOutcome, InstallReceipt};
use crate::plugin_operation::MAX_OPERATIONS;
use crate::plugin_operation::installation::{
    InstallIntent, InstallOperation, InstallPhase, InstallProblem, InstallStagingResolutionIntent,
    InstallStagingResolutionPermit, InstallStagingResolutionReceipt, MAX_INSTALL_INTENT_BYTES,
    MAX_INSTALL_STAGING_RESOLUTION_BYTES,
};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, ensure};
use sha2::{Digest as _, Sha256};

// The overview uses the same terminal set as the durable journal, not
// a separate notion of success. Keep the bounded read and saturation count
// on the exact same predicate. An operation whose staging was resolved keeps
// its phase as evidence, but nobody has to act on it any more.
macro_rules! unresolved_where {
    () => {
        " WHERE service_id = $1 AND phase NOT IN ('completed', 'authentication_pending', 'aborted') \
         AND staging_resolved_at_ms IS NULL"
    };
}

const UNRESOLVED_OVERVIEW_SQL: &str = concat!(
    "SELECT * FROM plugin_install_operations",
    unresolved_where!(),
    " ORDER BY updated_at_ms DESC, created_at_ms DESC, operation_id DESC LIMIT $2"
);
const RECENT_OVERVIEW_SQL: &str = "SELECT * FROM plugin_install_operations WHERE service_id = $1 \
     ORDER BY updated_at_ms DESC, created_at_ms DESC, operation_id DESC LIMIT $2";

/// An operation that holds its slot, as in the index `plugin_install_open_slot`.
/// Only these count against the limit. There is at most one for each Plugin of a
/// Machine, so the limit cannot be reached by history.
macro_rules! open_slot {
    () => {
        "phase NOT IN ('completed', 'authentication_pending', 'aborted') \
         AND staging_resolved_at_ms IS NULL"
    };
}

/// Rows read at once while the journal is checked at start.
const RECOVERY_PAGE: i64 = 1024;

/// The journal has no room. It was refused before anything was written, so no
/// step can have been sent and the Plugin does not need a fence.
#[derive(Debug)]
pub struct InstallJournalFull;

impl std::fmt::Display for InstallJournalFull {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("the install journal has no room for another open operation")
    }
}

impl std::error::Error for InstallJournalFull {}

#[derive(sqlx::FromRow)]
struct StagingResolutionRecord {
    operation_id: String,
    resolution_id: String,
    intent: String,
    intent_sha256: String,
    resolved_at_ms: i64,
}

impl StagingResolutionRecord {
    fn decode(self) -> Result<InstallStagingResolutionReceipt> {
        ensure!(
            self.intent.len() <= MAX_INSTALL_STAGING_RESOLUTION_BYTES
                && self.intent_sha256 == format!("{:x}", Sha256::digest(self.intent.as_bytes())),
            "invalid install staging resolution integrity"
        );
        let intent: InstallStagingResolutionIntent = serde_json::from_str(&self.intent)
            .map_err(|_| anyhow::anyhow!("invalid install staging resolution"))?;
        intent.validate()?;
        ensure!(
            intent.operation_id == self.operation_id
                && intent.resolution_id == self.resolution_id
                && self.resolved_at_ms > 0,
            "invalid install staging resolution identity"
        );
        Ok(InstallStagingResolutionReceipt {
            intent,
            resolved_at_ms: self.resolved_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct Record {
    operation_id: String,
    service_id: String,
    machine_id: String,
    plugin_id: String,
    intent: String,
    intent_sha256: String,
    phase: String,
    problem: Option<String>,
    attention_from: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
    machine_receipt: Option<String>,
    machine_receipt_sha256: Option<String>,
    staging_resolved_at_ms: Option<i64>,
}

impl Record {
    fn decode(self) -> Result<InstallOperation> {
        let machine_receipt = match (self.machine_receipt, self.machine_receipt_sha256) {
            (None, None) => None,
            (Some(document), Some(checksum)) => {
                ensure!(
                    document.len() <= 8192
                        && checksum == format!("{:x}", Sha256::digest(document.as_bytes())),
                    "invalid install Machine receipt integrity"
                );
                Some(
                    serde_json::from_str(&document)
                        .map_err(|_| anyhow::anyhow!("invalid install Machine receipt"))?,
                )
            }
            _ => anyhow::bail!("incomplete install Machine receipt"),
        };
        ensure!(
            self.intent.len() <= MAX_INSTALL_INTENT_BYTES
                && self.intent_sha256 == format!("{:x}", Sha256::digest(self.intent.as_bytes())),
            "invalid install intent integrity"
        );
        let intent: InstallIntent = serde_json::from_str(&self.intent)
            .map_err(|_| anyhow::anyhow!("invalid install intent"))?;
        ensure!(
            intent.operation_id == self.operation_id
                && intent.service_id == self.service_id
                && intent.machine_id == self.machine_id
                && intent.plugin_id == self.plugin_id,
            "install evidence identity mismatch"
        );
        let phase = serde_json::from_value(serde_json::Value::String(self.phase))
            .map_err(|_| anyhow::anyhow!("invalid install phase"))?;
        let problem = self
            .problem
            .map(|value| serde_json::from_str(&value))
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid install problem"))?;
        let attention_from = self
            .attention_from
            .map(|value| serde_json::from_value(serde_json::Value::String(value)))
            .transpose()
            .map_err(|_| anyhow::anyhow!("invalid install interruption phase"))?;
        let operation = InstallOperation {
            intent,
            phase,
            problem,
            attention_from,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            machine_receipt,
        };
        operation.validate()?;
        Ok(operation)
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

impl Store {
    /// Generation digests Devices still target: every open install operation
    /// and the newest operation of each (Machine, Plugin), whatever its phase,
    /// so Catalog retention keeps what an installed Device resolves.
    pub async fn plugin_install_generation_digests(&self) -> Result<Vec<String>> {
        dispatch!(self, plugin_install_generation_digests())
    }

    pub async fn plugin_install_staging_resolution(
        &self,
        operation: &str,
    ) -> Result<Option<InstallStagingResolutionReceipt>> {
        dispatch!(self, plugin_install_staging_resolution(operation))
    }

    /// Commit a separately authorized conclusion that one exact Machine
    /// attempt failed while still in content-addressed staging. The original
    /// operation and receipt remain unchanged for audit and deduplication.
    pub async fn resolve_plugin_install_staging(
        &self,
        permit: &InstallStagingResolutionPermit,
        before: &InstallOperation,
    ) -> Result<InstallStagingResolutionReceipt> {
        before.validate()?;
        let intent = permit.intent();
        ensure!(
            permit.within_budget() && intent.matches(before, &intent.observed_target)?,
            "installation staging resolution is not authorized"
        );
        let document = serde_json::to_string(intent)?;
        ensure!(
            document.len() <= MAX_INSTALL_STAGING_RESOLUTION_BYTES,
            "install staging resolution exceeds budget"
        );
        dispatch!(
            self,
            resolve_plugin_install_staging(permit, before, &document)
        )
    }

    /// Original forward observation only. Historical recovery needs a fresh,
    /// independent operation; this cannot overwrite terminal/uncertain state.
    pub async fn record_plugin_install_receipt(
        &self,
        intent: &InstallIntent,
        receipt: &InstallReceipt,
    ) -> Result<InstallOperation> {
        ensure!(
            receipt.matches(&intent.machine_step()?),
            "Machine install receipt target mismatch"
        );
        let document = serde_json::to_string(receipt)?;
        ensure!(
            document.len() <= 8192,
            "Machine install receipt exceeds budget"
        );
        dispatch!(
            self,
            record_plugin_install_receipt(intent, receipt, &document)
        )
    }

    /// Fresh recovery observation for one already-fenced attempt. The caller
    /// supplies the complete snapshot it inspected; the transaction compares
    /// that snapshot under the journal lock before accepting a terminal receipt.
    /// This never recreates the original installation authority or dispatches a
    /// Machine effect.
    pub async fn reconcile_plugin_install_receipt(
        &self,
        before: &InstallOperation,
        receipt: &InstallReceipt,
    ) -> Result<InstallOperation> {
        before.validate()?;
        ensure!(
            before.intent.schema == 2
                && before.phase == InstallPhase::NeedsAttention
                && matches!(
                    before.attention_from,
                    Some(InstallPhase::Installing | InstallPhase::MachineAcknowledged)
                )
                && (before.attention_from == Some(InstallPhase::MachineAcknowledged)
                    || before.machine_receipt.as_ref().is_none_or(|saved| {
                        matches!(&saved.outcome, InstallOutcome::Pending { .. })
                    }))
                && receipt.matches(&before.intent.machine_step()?)
                && (matches!(
                    receipt.outcome,
                    InstallOutcome::Applied { .. } | InstallOutcome::Rejected { .. }
                ) || receipt.outcome.retryable_staging_failure()),
            "installation is not eligible for terminal receipt reconciliation"
        );
        if before.attention_from == Some(InstallPhase::MachineAcknowledged) {
            ensure!(
                before.machine_receipt.as_ref() == Some(receipt)
                    && matches!(receipt.outcome, InstallOutcome::Applied { .. }),
                "acknowledged installation recovery must retain its applied receipt"
            );
        } else if let Some(saved) = &before.machine_receipt {
            ensure!(
                !receipt.outcome.retryable_staging_failure()
                    || matches!(
                        saved.outcome,
                        InstallOutcome::Pending {
                            phase: crate::machine_protocol::plugin_install::InstallPhase::Prepared
                                | crate::machine_protocol::plugin_install::InstallPhase::Staging
                        }
                    ),
                "staging evidence cannot replace a later Machine phase"
            );
            ensure!(
                !matches!(receipt.outcome, InstallOutcome::Rejected { .. })
                    || matches!(
                        &saved.outcome,
                        InstallOutcome::Pending {
                            phase: crate::machine_protocol::plugin_install::InstallPhase::Prepared
                        }
                    ),
                "rejected installation receipt cannot follow staging"
            );
        }
        let document = serde_json::to_string(receipt)?;
        ensure!(
            document.len() <= 8192,
            "Machine install receipt exceeds budget"
        );
        dispatch!(
            self,
            reconcile_plugin_install_receipt(before, receipt, &document)
        )
    }

    pub async fn begin_plugin_install(&self, intent: &InstallIntent) -> Result<()> {
        intent.validate()?;
        let document = serde_json::to_string(intent)?;
        ensure!(
            document.len() <= MAX_INSTALL_INTENT_BYTES,
            "install intent exceeds budget"
        );
        dispatch!(self, begin_plugin_install(intent, &document))
    }

    pub async fn plugin_install_operation(&self, id: &str) -> Result<Option<InstallOperation>> {
        dispatch!(self, plugin_install_operation(id))
    }

    /// Newest unresolved attempts across this Service, independently of recent history.
    pub async fn unresolved_plugin_install_operations(
        &self,
        service: &str,
        limit: usize,
    ) -> Result<Vec<InstallOperation>> {
        dispatch!(
            self,
            overview_plugin_install_operations(
                service,
                i64::try_from(limit.clamp(1, 50))?,
                UNRESOLVED_OVERVIEW_SQL
            )
        )
    }

    pub async fn recent_plugin_install_operations(
        &self,
        service: &str,
        limit: usize,
    ) -> Result<Vec<InstallOperation>> {
        dispatch!(
            self,
            overview_plugin_install_operations(
                service,
                i64::try_from(limit.clamp(1, 50))?,
                RECENT_OVERVIEW_SQL
            )
        )
    }

    pub async fn page_plugin_install_operations(
        &self,
        service: &str,
        page: &PluginOperationPage,
    ) -> Result<Vec<InstallOperation>> {
        dispatch!(self, page_plugin_install_operations(service, page))
    }

    /// Used when the bounded unresolved read is saturated, so the summary
    /// does not silently under-count attention.
    pub async fn unresolved_plugin_install_count(&self, service: &str) -> Result<usize> {
        dispatch!(self, unresolved_plugin_install_count(service))
    }

    pub async fn plugin_install_history(
        &self,
        service: &str,
        machine: &str,
        plugin: &str,
    ) -> Result<Vec<InstallOperation>> {
        dispatch!(self, plugin_install_history(service, machine, plugin))
    }

    pub async fn advance_plugin_install(
        &self,
        intent: &InstallIntent,
        from: InstallPhase,
        to: InstallPhase,
        problem: Option<InstallProblem>,
    ) -> Result<()> {
        intent.validate()?;
        ensure!(from.permits(to), "invalid install transition");
        ensure!(
            (to != InstallPhase::NeedsAttention || problem.is_some())
                && (to != InstallPhase::Aborted || problem.is_some())
                && (from != InstallPhase::Installing
                    || to != InstallPhase::Aborted
                    || problem == Some(InstallProblem::TransportNotSent)),
            "install transition lacks evidence"
        );
        dispatch!(self, advance_plugin_install(intent, from, to, problem))
    }

    /// Retire an operation that failed or was interrupted while still
    /// `Prepared`. The Machine step is sent only after `Installing` commits,
    /// so this evidence proves nothing was dispatched.
    pub async fn abort_unsent_plugin_install(
        &self,
        intent: &InstallIntent,
    ) -> Result<InstallOperation> {
        intent.validate()?;
        dispatch!(self, abort_unsent_plugin_install(intent))
    }

    /// Startup only: no Machine commands or authentication writes. Each
    /// interrupted phase becomes fenced evidence, never a renewed grant.
    pub async fn recover_plugin_installs(&self, service: &str) -> Result<Vec<InstallOperation>> {
        dispatch!(self, recover_plugin_installs(service))
    }
}

/// The whole journal, checked row by row. It only keeps what is open, so that its
/// length does not matter.
#[derive(Default)]
struct History {
    resolutions: std::collections::BTreeMap<String, InstallStagingResolutionReceipt>,
    resolved: usize,
    last_resolution: String,
    last: String,
    open: Vec<InstallOperation>,
}

impl History {
    fn resolution(&mut self, record: StagingResolutionRecord) -> Result<()> {
        let receipt = record.decode()?;
        self.last_resolution
            .clone_from(&receipt.intent.operation_id);
        self.resolutions
            .insert(self.last_resolution.clone(), receipt);
        Ok(())
    }

    fn operation(&mut self, record: Record) -> Result<()> {
        let marker = record.staging_resolved_at_ms;
        let operation = record.decode()?;
        self.last.clone_from(&operation.intent.operation_id);
        match (marker, self.resolutions.get(&self.last)) {
            (None, None) => {
                if !operation.phase.terminal() {
                    self.open.push(operation);
                }
            }
            (Some(_), None) => {
                anyhow::bail!("install staging resolution marker lost its audit")
            }
            (marker, Some(resolution)) => {
                ensure!(
                    marker == Some(resolution.resolved_at_ms)
                        && resolution
                            .intent
                            .matches(&operation, &resolution.intent.observed_target)?,
                    "install staging resolution does not match its operation"
                );
                self.resolved += 1;
            }
        }
        Ok(())
    }

    fn open(self) -> Result<Vec<InstallOperation>> {
        ensure!(
            self.resolved == self.resolutions.len(),
            "install staging resolution lost its operation"
        );
        Ok(self.open)
    }
}

macro_rules! implement_journal {
    ($backend:ty, $durability:literal, $lock:literal, $contains:literal, $collation:literal) => {
        impl $backend {
            async fn plugin_install_staging_resolution(&self, operation: &str) -> Result<Option<InstallStagingResolutionReceipt>> {
                let Some(record) = sql::query_as::<_, StagingResolutionRecord>(
                    "SELECT * FROM plugin_install_staging_resolutions WHERE operation_id = $1"
                ).bind(operation).fetch_optional(&self.pool).await? else {
                    return Ok(None);
                };
                let resolution = record.decode()?;
                let saved = sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_install_operations WHERE operation_id = $1"
                ).bind(operation).fetch_one(&self.pool).await?;
                ensure!(
                    saved.staging_resolved_at_ms == Some(resolution.resolved_at_ms),
                    "install staging resolution marker is invalid"
                );
                let operation = saved.decode()?;
                ensure!(
                    resolution.intent.matches(&operation, &resolution.intent.observed_target)?,
                    "install staging resolution does not match its operation"
                );
                Ok(Some(resolution))
            }

            async fn resolve_plugin_install_staging(
                &self,
                permit: &InstallStagingResolutionPermit,
                before: &InstallOperation,
                document: &str,
            ) -> Result<InstallStagingResolutionReceipt> {
                let intent = permit.intent();
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let locked = sql::query(
                    "UPDATE plugin_install_operations SET phase = phase \
                     WHERE operation_id = $1 AND phase = 'needs_attention'"
                ).bind(&intent.operation_id).execute(&mut *tx).await?;
                ensure!(locked.rows_affected() == 1, "install staging resolution phase changed");
                let saved = sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_install_operations WHERE operation_id = $1"
                ).bind(&intent.operation_id).fetch_one(&mut *tx).await?;
                ensure!(saved.staging_resolved_at_ms.is_none(), "install staging slot is already resolved");
                let saved = saved.decode()?;
                ensure!(
                    saved == *before && intent.matches(&saved, &intent.observed_target)?,
                    "install staging resolution evidence changed"
                );
                ensure!(permit.within_budget(), "install staging resolution approval expired while waiting");
                let now = chrono::Utc::now().timestamp_millis();
                let inserted = sql::query(
                    "INSERT INTO plugin_install_staging_resolutions \
                     (operation_id, resolution_id, intent, intent_sha256, resolved_at_ms) \
                     VALUES ($1, $2, $3, $4, $5)"
                ).bind(&intent.operation_id).bind(&intent.resolution_id).bind(document)
                    .bind(format!("{:x}", Sha256::digest(document.as_bytes())))
                    .bind(now).execute(&mut *tx).await?;
                ensure!(inserted.rows_affected() == 1, "install staging resolution was not persisted");
                let released = sql::query(
                    "UPDATE plugin_install_operations SET staging_resolved_at_ms = $2 \
                     WHERE operation_id = $1 AND phase = 'needs_attention' \
                       AND staging_resolved_at_ms IS NULL"
                ).bind(&intent.operation_id).bind(now).execute(&mut *tx).await?;
                ensure!(released.rows_affected() == 1, "install staging slot was not released");
                ensure!(permit.within_budget(), "install staging resolution approval expired before commit");
                sql::commit(tx).await.context("committing install staging resolution")?;
                Ok(InstallStagingResolutionReceipt { intent: intent.clone(), resolved_at_ms: now })
            }

            async fn begin_plugin_install(&self, intent: &InstallIntent, document: &str) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let now = chrono::Utc::now().timestamp_millis();
                ensure!(now > 0 && now < intent.expires_at_ms, "install approval expired while waiting");
                let (open, conflicts): (i64, i64) = sql::query_as(concat!(
                    "SELECT (SELECT COUNT(*) FROM plugin_install_operations WHERE ", open_slot!(), "), \
                     (SELECT COUNT(*) FROM plugin_install_operations \
                        WHERE operation_id = $1 OR (machine_id = $2 AND plugin_id = $3 AND ", open_slot!(), ")) \
                     + (SELECT COUNT(*) FROM plugin_uninstall_operations \
                        WHERE machine_id = $2 AND plugin_id = $3 AND phase NOT IN ('completed', 'compensated', 'aborted'))"
                )).bind(&intent.operation_id).bind(&intent.machine_id).bind(&intent.plugin_id)
                    .fetch_one(&mut *tx).await?;
                // A conflict proves another operation and keeps its own error.
                ensure!(conflicts == 0, "install slot unavailable");
                if open >= MAX_OPERATIONS {
                    sql::rollback(tx).await?;
                    return Err(InstallJournalFull.into());
                }
                let inserted = sql::query(
                    "INSERT INTO plugin_install_operations \
                     (operation_id, service_id, machine_id, plugin_id, intent, intent_sha256, phase, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, 'prepared', $7, $7)"
                ).bind(&intent.operation_id).bind(&intent.service_id).bind(&intent.machine_id).bind(&intent.plugin_id)
                    .bind(document).bind(format!("{:x}", Sha256::digest(document.as_bytes())))
                    .bind(now).execute(&mut *tx).await?;
                ensure!(inserted.rows_affected() == 1, "install slot unavailable");
                sql::commit(tx).await.context("committing install intent")
            }

            async fn plugin_install_operation(&self, id: &str) -> Result<Option<InstallOperation>> {
                sql::query_as::<_, Record>("SELECT * FROM plugin_install_operations WHERE operation_id = $1")
                    .bind(id).fetch_optional(&self.pool).await?.map(Record::decode).transpose()
            }

            async fn overview_plugin_install_operations(&self, service: &str, limit: i64, sql: &str) -> Result<Vec<InstallOperation>> {
                sql::query_as::<_, Record>(sql)
                    .bind(service).bind(limit).fetch_all(&self.pool).await?
                    .into_iter().map(Record::decode).collect()
            }

            async fn page_plugin_install_operations(&self, service: &str, page: &PluginOperationPage) -> Result<Vec<InstallOperation>> {
                let sql = PluginOperationPage::sql("plugin_install_operations", $contains, $collation);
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

            async fn unresolved_plugin_install_count(&self, service: &str) -> Result<usize> {
                let count: i64 = sql::query_scalar(concat!("SELECT COUNT(*) FROM plugin_install_operations", unresolved_where!()))
                    .bind(service).fetch_one(&self.pool).await?;
                Ok(usize::try_from(count)?)
            }

            async fn plugin_install_history(&self, service: &str, machine: &str, plugin: &str) -> Result<Vec<InstallOperation>> {
                sql::query_as::<_, Record>(
                    "SELECT * FROM plugin_install_operations WHERE service_id = $1 AND machine_id = $2 AND plugin_id = $3 \
                     ORDER BY created_at_ms DESC, operation_id DESC LIMIT 32"
                ).bind(service).bind(machine).bind(plugin).fetch_all(&self.pool).await?
                    .into_iter().map(Record::decode).collect()
            }

            async fn advance_plugin_install(&self, intent: &InstallIntent, from: InstallPhase, to: InstallPhase, problem: Option<InstallProblem>) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let saved = sql::query_as::<_, Record>("SELECT * FROM plugin_install_operations WHERE operation_id = $1")
                    .bind(&intent.operation_id).fetch_one(&mut *tx).await?.decode()?;
                ensure!(saved.intent == *intent && saved.phase == from, "install evidence changed");
                let now = chrono::Utc::now().timestamp_millis().max(saved.updated_at_ms);
                InstallOperation {
                    phase: to, problem,
                    attention_from: (to == InstallPhase::NeedsAttention).then_some(from),
                    updated_at_ms: now, ..saved
                }.validate()?;
                let changed = sql::query(
                    "UPDATE plugin_install_operations SET phase = $3, problem = $4, \
                     attention_from = CASE WHEN $3 = 'needs_attention' THEN phase ELSE attention_from END, updated_at_ms = $5 \
                     WHERE operation_id = $1 AND phase = $2"
                ).bind(&intent.operation_id).bind(from.as_str()).bind(to.as_str())
                    .bind(problem.map(|p| serde_json::to_string(&p)).transpose()?)
                    .bind(now).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "install phase changed");
                sql::commit(tx).await.context("committing install progress")
            }

            async fn abort_unsent_plugin_install(&self, intent: &InstallIntent) -> Result<InstallOperation> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let record = sql::query_as::<_, Record>("SELECT * FROM plugin_install_operations WHERE operation_id = $1")
                    .bind(&intent.operation_id).fetch_one(&mut *tx).await?;
                let resolved = record.staging_resolved_at_ms.is_some();
                let saved = record.decode()?;
                ensure!(
                    saved.intent == *intent && saved.phase == InstallPhase::NeedsAttention
                        && saved.attention_from == Some(InstallPhase::Prepared)
                        && saved.machine_receipt.is_none() && !resolved,
                    "install was not retired before dispatch"
                );
                let aborted = InstallOperation {
                    phase: InstallPhase::Aborted, problem: Some(InstallProblem::TransportNotSent),
                    attention_from: None,
                    updated_at_ms: chrono::Utc::now().timestamp_millis().max(saved.updated_at_ms), ..saved
                };
                aborted.validate()?;
                let changed = sql::query(
                    "UPDATE plugin_install_operations SET phase = 'aborted', problem = $2, attention_from = NULL, updated_at_ms = $3 \
                     WHERE operation_id = $1 AND phase = 'needs_attention' AND attention_from = 'prepared'"
                ).bind(&intent.operation_id).bind(serde_json::to_string(&InstallProblem::TransportNotSent)?)
                    .bind(aborted.updated_at_ms).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "install phase changed");
                sql::commit(tx).await.context("committing unsent install abort")?;
                Ok(aborted)
            }

            async fn record_plugin_install_receipt(&self, intent: &InstallIntent, receipt: &InstallReceipt, document: &str) -> Result<InstallOperation> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let saved = sql::query_as::<_, Record>("SELECT * FROM plugin_install_operations WHERE operation_id = $1")
                    .bind(&intent.operation_id).fetch_one(&mut *tx).await?.decode()?;
                ensure!(saved.intent == *intent && saved.phase == InstallPhase::Installing && saved.machine_receipt.is_none(), "install receipt compare-and-swap failed");
                let (phase, problem) = match receipt.outcome {
                    InstallOutcome::Applied { .. } => (InstallPhase::MachineAcknowledged, None),
                    InstallOutcome::Rejected { .. } => (InstallPhase::Aborted, Some(InstallProblem::MachineRejected)),
                    InstallOutcome::Pending { .. } | InstallOutcome::Unknown { .. } => (InstallPhase::NeedsAttention, Some(InstallProblem::UnknownMachineOutcome)),
                };
                let next = InstallOperation {
                    phase, problem,
                    attention_from: (phase == InstallPhase::NeedsAttention).then_some(InstallPhase::Installing),
                    updated_at_ms: chrono::Utc::now().timestamp_millis().max(saved.updated_at_ms),
                    machine_receipt: Some(receipt.clone()), ..saved
                };
                next.validate()?;
                let changed = sql::query(
                    "UPDATE plugin_install_operations SET phase = $2, problem = $3, attention_from = $4, updated_at_ms = $5, \
                     machine_receipt = $6, machine_receipt_sha256 = $7 \
                     WHERE operation_id = $1 AND phase = 'installing' AND machine_receipt IS NULL AND machine_receipt_sha256 IS NULL"
                ).bind(&intent.operation_id).bind(next.phase.as_str())
                    .bind(next.problem.map(|p| serde_json::to_string(&p)).transpose()?)
                    .bind(next.attention_from.map(InstallPhase::as_str)).bind(next.updated_at_ms)
                    .bind(document).bind(format!("{:x}", Sha256::digest(document.as_bytes())))
                    .execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "install receipt changed");
                sql::commit(tx).await.context("committing Machine installation receipt")?;
                Ok(next)
            }

            async fn reconcile_plugin_install_receipt(&self, before: &InstallOperation, receipt: &InstallReceipt, document: &str) -> Result<InstallOperation> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let saved = sql::query_as::<_, Record>("SELECT * FROM plugin_install_operations WHERE operation_id = $1")
                    .bind(&before.intent.operation_id).fetch_one(&mut *tx).await?.decode()?;
                ensure!(saved == *before, "install reconciliation evidence changed");
                let (phase, problem, attention_from) = match receipt.outcome {
                    InstallOutcome::Applied { .. } => (InstallPhase::MachineAcknowledged, None, None),
                    InstallOutcome::Rejected { .. } => (InstallPhase::Aborted, Some(InstallProblem::MachineRejected), None),
                    InstallOutcome::Unknown { .. } if receipt.outcome.retryable_staging_failure() =>
                        (InstallPhase::NeedsAttention, Some(InstallProblem::UnknownMachineOutcome), Some(InstallPhase::Installing)),
                    InstallOutcome::Pending { .. } | InstallOutcome::Unknown { .. } => anyhow::bail!("nonterminal receipt cannot resolve installation"),
                };
                let next = InstallOperation {
                    phase,
                    problem,
                    attention_from,
                    updated_at_ms: chrono::Utc::now().timestamp_millis().max(saved.updated_at_ms),
                    machine_receipt: Some(receipt.clone()),
                    ..saved
                };
                next.validate()?;
                let changed = sql::query(
                    "UPDATE plugin_install_operations SET phase = $2, problem = $3, attention_from = $8, updated_at_ms = $4, \
                     machine_receipt = $5, machine_receipt_sha256 = $6 \
                     WHERE operation_id = $1 AND phase = 'needs_attention' AND updated_at_ms = $7"
                ).bind(&before.intent.operation_id).bind(next.phase.as_str())
                    .bind(next.problem.map(|p| serde_json::to_string(&p)).transpose()?)
                    .bind(next.updated_at_ms).bind(document)
                    .bind(format!("{:x}", Sha256::digest(document.as_bytes())))
                    .bind(before.updated_at_ms).bind(next.attention_from.map(InstallPhase::as_str)).execute(&mut *tx).await?;
                ensure!(changed.rows_affected() == 1, "install reconciliation changed");
                sql::commit(tx).await.context("committing reconciled Machine installation receipt")?;
                Ok(next)
            }

            async fn recover_plugin_installs(&self, service: &str) -> Result<Vec<InstallOperation>> {
                let mut tx = sql::begin(&self.pool).await?;
                sql::query($durability).execute(&mut *tx).await?;
                sql::query($lock).execute(&mut *tx).await?;
                let mut history = History::default();
                loop {
                    let page = sql::query_as::<_, StagingResolutionRecord>(
                        "SELECT * FROM plugin_install_staging_resolutions WHERE operation_id > $1 \
                         ORDER BY operation_id ASC LIMIT $2"
                    ).bind(&history.last_resolution).bind(RECOVERY_PAGE).fetch_all(&mut *tx).await?;
                    if page.is_empty() { break; }
                    for record in page { history.resolution(record)?; }
                }
                loop {
                    let page = sql::query_as::<_, Record>(
                        "SELECT * FROM plugin_install_operations WHERE operation_id > $1 \
                         ORDER BY operation_id ASC LIMIT $2"
                    ).bind(&history.last).bind(RECOVERY_PAGE).fetch_all(&mut *tx).await?;
                    if page.is_empty() { break; }
                    for record in page { history.operation(record)?; }
                }
                let mut operations = history.open()?;
                ensure!(operations.iter().all(|op| op.intent.service_id == service), "unfinished install belongs to another Service");
                let now = chrono::Utc::now().timestamp_millis();
                ensure!(now > 0, "invalid recovery time");
                for op in &mut operations {
                    if op.phase == InstallPhase::NeedsAttention { continue; }
                    let changed = sql::query(
                        "UPDATE plugin_install_operations SET attention_from = phase, phase = 'needs_attention', problem = $2, updated_at_ms = $3 \
                         WHERE operation_id = $1 AND phase = $4"
                    ).bind(&op.intent.operation_id).bind(serde_json::to_string(&InstallProblem::Interrupted)?)
                        .bind(now.max(op.updated_at_ms)).bind(op.phase.as_str()).execute(&mut *tx).await?;
                    ensure!(changed.rows_affected() == 1, "install recovery changed");
                    op.attention_from = Some(op.phase);
                    op.phase = InstallPhase::NeedsAttention;
                    op.problem = Some(InstallProblem::Interrupted);
                    op.updated_at_ms = now.max(op.updated_at_ms);
                    op.validate()?;
                }
                sql::commit(tx).await.context("committing install recovery fences")?;
                Ok(operations)
            }
        }
    };
}

implement_journal!(
    PostgresStorage,
    "SET LOCAL synchronous_commit = on",
    "LOCK TABLE plugin_uninstall_operations, plugin_install_operations, plugin_install_staging_resolutions IN SHARE ROW EXCLUSIVE MODE",
    "strpos",
    r#""C""#
);
implement_journal!(
    SqliteStorage,
    "SELECT 1",
    "UPDATE plugin_install_operations SET phase = phase WHERE 0",
    "instr",
    "BINARY"
);

impl PostgresStorage {
    async fn plugin_install_generation_digests(&self) -> Result<Vec<String>> {
        sql::query_scalar(
            "SELECT DISTINCT intent::jsonb ->> 'generation_digest' \
             FROM plugin_install_operations \
             WHERE intent::jsonb ->> 'generation_digest' IS NOT NULL \
             AND (phase NOT IN ('completed', 'aborted') \
                  OR (machine_id, plugin_id, created_at_ms) IN ( \
                      SELECT machine_id, plugin_id, max(created_at_ms) \
                      FROM plugin_install_operations GROUP BY machine_id, plugin_id))",
        )
        .fetch_all(&self.pool)
        .await
        .context("list targeted Plugin generations")
    }
}

impl SqliteStorage {
    async fn plugin_install_generation_digests(&self) -> Result<Vec<String>> {
        sql::query_scalar(
            "SELECT DISTINCT json_extract(intent, '$.generation_digest') \
             FROM plugin_install_operations \
             WHERE json_extract(intent, '$.generation_digest') IS NOT NULL \
             AND (phase NOT IN ('completed', 'aborted') \
                  OR (machine_id, plugin_id, created_at_ms) IN ( \
                      SELECT machine_id, plugin_id, max(created_at_ms) \
                      FROM plugin_install_operations GROUP BY machine_id, plugin_id))",
        )
        .fetch_all(&self.pool)
        .await
        .context("list targeted SQLite Plugin generations")
    }
}

#[cfg(any(test, feature = "test-support"))]
mod fill;
#[cfg(test)]
mod tests;

#[cfg(test)]
mod overview_tests {
    use super::*;

    #[test]
    fn upgrade_overview_terminal_sql_matches_journal() {
        let phases = [
            InstallPhase::Prepared,
            InstallPhase::SyncingAuthentication,
            InstallPhase::Installing,
            InstallPhase::MachineAcknowledged,
            InstallPhase::Completed,
            InstallPhase::AuthenticationPending,
            InstallPhase::Aborted,
            InstallPhase::NeedsAttention,
        ];
        let expected = phases
            .into_iter()
            .filter(|phase| phase.terminal())
            .map(InstallPhase::as_str)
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
        use crate::plugin_operation::installation::fixture;
        store.migrate().await.unwrap();
        for index in 0..53 {
            let mut intent = fixture(&format!("overview-{index:02}"));
            intent.plugin_id = format!("overview-{index:02}");
            store.begin_plugin_install(&intent).await.unwrap();
        }
        for (id, phase) in [
            ("overview-aborted", InstallPhase::Aborted),
            ("overview-completed", InstallPhase::Completed),
            ("overview-auth-pending", InstallPhase::AuthenticationPending),
        ] {
            let mut intent = fixture(id);
            intent.plugin_id = id.into();
            store.begin_plugin_install(&intent).await.unwrap();
            if phase == InstallPhase::Aborted {
                store
                    .advance_plugin_install(
                        &intent,
                        InstallPhase::Prepared,
                        phase,
                        Some(InstallProblem::PreconditionsChanged),
                    )
                    .await
                    .unwrap();
            } else {
                for (from, to) in [
                    (InstallPhase::Prepared, InstallPhase::Installing),
                    (InstallPhase::Installing, InstallPhase::MachineAcknowledged),
                    (InstallPhase::MachineAcknowledged, phase),
                ] {
                    store
                        .advance_plugin_install(
                            &intent,
                            from,
                            to,
                            (to == InstallPhase::AuthenticationPending)
                                .then_some(InstallProblem::AuthenticationSyncFailed),
                        )
                        .await
                        .unwrap();
                }
            }
        }
        let mut foreign = fixture("overview-other-service");
        foreign.service_id = "other-service".into();
        foreign.plugin_id = "other-slot".into();
        store.begin_plugin_install(&foreign).await.unwrap();
    }

    async fn query_contract(store: &Store) {
        seed_overview_operations(store).await;
        // Make ordering independent of clock resolution, with both tie-breaks.
        store
            .execute_for_test(
                "UPDATE plugin_install_operations SET created_at_ms=100, updated_at_ms=200",
            )
            .await
            .unwrap();
        store.execute_for_test("UPDATE plugin_install_operations SET created_at_ms=110 WHERE plugin_id='overview-00'").await.unwrap();
        store.execute_for_test("UPDATE plugin_install_operations SET updated_at_ms=300 WHERE plugin_id='overview-01'").await.unwrap();
        store.execute_for_test("UPDATE plugin_install_operations SET updated_at_ms=400 WHERE phase NOT IN ('prepared')").await.unwrap();
        let unresolved = store
            .unresolved_plugin_install_operations("service-test", usize::MAX)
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
                .unresolved_plugin_install_count("service-test")
                .await
                .unwrap(),
            53
        );
        assert_eq!(
            store
                .unresolved_plugin_install_operations("service-test", 0)
                .await
                .unwrap()
                .len(),
            1
        );
        let recent = store
            .recent_plugin_install_operations("service-test", 3)
            .await
            .unwrap();
        assert_eq!(recent.len(), 3);
        assert!(recent.iter().all(|op| op.phase.terminal()));
        assert!(
            recent
                .iter()
                .any(|op| op.phase == InstallPhase::AuthenticationPending)
        );
        assert_eq!(
            store
                .recent_plugin_install_operations("other-service", 50)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .recent_plugin_install_operations("service-test", 0)
                .await
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            store
                .recent_plugin_install_operations("service-test", 100)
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
            .page_plugin_install_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(first[0].intent.plugin_id, "overview-00");
        page.after = Some((first[0].created_at_ms, first[0].intent.operation_id.clone()));
        let second = store
            .page_plugin_install_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(second[0].intent.plugin_id, "overview-52");
        page.after = Some((
            second[0].created_at_ms,
            second[0].intent.operation_id.clone(),
        ));
        let third = store
            .page_plugin_install_operations("service-test", &page)
            .await
            .unwrap();
        assert_eq!(third[0].intent.plugin_id, "overview-01");
        page.after = Some((third[0].created_at_ms, third[0].intent.operation_id.clone()));
        assert!(
            store
                .page_plugin_install_operations("service-test", &page)
                .await
                .unwrap()
                .is_empty()
        );
        page.after = None;
        page.from_ms = 101;
        page.to_ms = 109;
        assert!(
            store
                .page_plugin_install_operations("service-test", &page)
                .await
                .unwrap()
                .is_empty()
        );
        assert!(
            store
                .page_plugin_install_operations("other-service", &page)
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
