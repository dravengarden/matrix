//! Controller fact types, capture and durable ledger.

pub mod capture;
mod copy_out;
pub mod events_map;
pub mod families;
mod health;
mod ledger;
pub mod metric_registry;
mod retention;
mod sqlite;
mod vocabulary;

#[cfg(test)]
mod tests;

use std::collections::BTreeMap;
use std::sync::{
    Arc,
    atomic::{AtomicU8, Ordering},
};

use anyhow::{Result, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sha2::{Digest as _, Sha256};

use super::turn_cache_facts::BackfillState;
use super::{ObservedStorageMetrics, StorageBackend, Store};
pub use copy_out::{EvalCopyCursor, EvalStoredFact, EvalUnsent};
pub use families::{DimSpec, Family, FamilySpec};
use families::{is_lower_hex, is_token48};
pub use health::{EvalHealthCounts, EvalLaneCounts};
pub use ledger::{EvalDigestKind, EvalProjectorError, EvalProjectorState};
pub use retention::{
    EVAL_DAY_MS, EVAL_HOUR_MS, EVAL_PRUNE_BATCH, EvalAccountWindow, eval_day_start,
};

pub(super) use sqlite::{durable_sqlite_path, evals_path, migrate_evals_sqlite};

#[derive(Debug, Default, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[repr(u8)]
#[serde(rename_all = "snake_case")]
pub enum EvalsMode {
    #[default]
    Off,
    Monitor,
    Full,
}

impl EvalsMode {
    #[must_use]
    pub fn parse(value: &str) -> Option<Self> {
        match value {
            "off" => Some(Self::Off),
            "monitor" => Some(Self::Monitor),
            "full" => Some(Self::Full),
            _ => None,
        }
    }

    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "off",
            Self::Monitor => "monitor",
            Self::Full => "full",
        }
    }

    #[must_use]
    pub const fn enabled(self) -> bool {
        !matches!(self, Self::Off)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalLane {
    Capture,
    Projector,
}

impl EvalLane {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Capture => "capture",
            Self::Projector => "projector",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct EvalSessionKey {
    pub session_id: String,
    pub session_created_at_ms: i64,
}

#[derive(Debug, Default, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalEnvelope {
    pub owner_user_id: Option<String>,
    pub session_id: Option<String>,
    pub session_created_at_ms: Option<i64>,
    pub agent_no: Option<i32>,
    pub session_origin: Option<String>,
    pub eval_trial_id: Option<String>,
    pub task_episode_id: Option<String>,
    pub turn_seq: Option<i64>,
    pub provider: Option<String>,
    pub provider_version: Option<String>,
    pub model: Option<String>,
    pub effort: Option<String>,
    pub account_id: Option<String>,
    pub machine_id: Option<String>,
    pub execution_mode: Option<String>,
    pub workspace_key: Option<String>,
    pub release_set_digest: Option<String>,
    pub config_digest: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalFact {
    pub fact_id: String,
    pub family: Family,
    pub schema_version: i32,
    pub observed_at_ms: i64,
    pub ingested_at_ms: i64,
    pub lane: EvalLane,
    #[serde(flatten)]
    pub envelope: EvalEnvelope,
    pub dims: BTreeMap<String, Value>,
    pub measures: BTreeMap<String, i64>,
}

impl EvalFact {
    /// Use a tuple of the family's source-key fields in contract order.
    /// Tuples are encoded as JSON arrays, including one-field tuples.
    pub fn new(
        family: Family,
        lane: EvalLane,
        observed_at_ms: i64,
        source_key: &impl Serialize,
    ) -> Result<Self> {
        Ok(Self {
            fact_id: fact_id(family, &canonical_json(serde_json::to_value(source_key)?)?),
            family,
            schema_version: family.spec().schema_version,
            observed_at_ms,
            ingested_at_ms: now_ms(),
            lane,
            envelope: EvalEnvelope::default(),
            dims: BTreeMap::new(),
            measures: BTreeMap::new(),
        })
    }

    pub fn validate(&self) -> Result<()> {
        let spec = self.family.spec();
        ensure!(
            self.schema_version == spec.schema_version,
            "invalid eval schema version"
        );
        ensure!(is_lower_hex(&self.fact_id, 32), "invalid eval fact id");
        for (key, value) in &self.dims {
            ensure!(
                spec.dims
                    .iter()
                    .any(|(name, kind)| *name == key && kind.accepts(value)),
                "invalid dimension for eval family {}",
                self.family.as_str()
            );
        }
        ensure!(
            self.measures
                .keys()
                .all(|key| spec.measures.contains(&key.as_str())),
            "undeclared measure for eval family {}",
            self.family.as_str()
        );
        self.envelope.validate()
    }
}

impl EvalEnvelope {
    fn validate(&self) -> Result<()> {
        ensure!(
            self.session_created_at_ms.is_none_or(|value| value > 0),
            "invalid eval session creation time"
        );
        ensure!(
            self.agent_no.is_none_or(|value| value > 0),
            "invalid eval agent number"
        );
        ensure!(
            self.session_origin.as_deref().is_none_or(|value| matches!(
                value,
                "system" | "managed_child" | "automation" | "eval_trial" | "interactive"
            )),
            "invalid eval session origin"
        );
        ensure!(
            self.execution_mode
                .as_deref()
                .is_none_or(|value| matches!(value, "native" | "remote" | "split")),
            "invalid eval execution mode"
        );
        ensure!(
            self.workspace_key
                .as_deref()
                .is_none_or(|key| is_lower_hex(key, 16)),
            "invalid eval workspace key"
        );
        for digest in [
            self.release_set_digest.as_deref(),
            self.config_digest.as_deref(),
        ]
        .into_iter()
        .flatten()
        {
            ensure!(is_lower_hex(digest, 64), "invalid eval digest reference");
        }
        Ok(())
    }
}

/// The first 128 bits of SHA-256 over the family, unit separator and
/// canonical source key. Live and replay producers share this encoding.
#[must_use]
pub fn fact_id(family: Family, canonical_source_key: &str) -> String {
    let mut digest = Sha256::new();
    digest.update(family.as_str());
    digest.update(b"\x1f");
    digest.update(canonical_source_key);
    format!("{:x}", digest.finalize())[..32].to_owned()
}

fn canonical_json(mut value: Value) -> Result<String> {
    value.sort_all_objects();
    Ok(serde_json::to_string(&value)?)
}

fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Shared state for store observations. Read-only startup checks construct
/// the default and never open or create an eval ledger.
#[derive(Default)]
pub(super) struct StoreObservation {
    pub(super) metrics: tokio::sync::Mutex<Option<ObservedStorageMetrics>>,
    eval_ledger: Option<EvalLedger>,
    evals_mode: AtomicU8,
    cache_events_copied: tokio::sync::OnceCell<()>,
    turn_facts_copied: tokio::sync::OnceCell<()>,
    facts_beside: tokio::sync::OnceCell<sqlx::SqlitePool>,
    turn_cache_backfill: parking_lot::Mutex<BackfillState>,
}

pub(super) use sqlite::SqliteLedger as EvalLedger;

impl Store {
    pub(super) async fn with_eval_ledger(backend: StorageBackend) -> Result<Self> {
        let StorageBackend::Sqlite(main) = &backend else {
            anyhow::bail!("PostgreSQL is not supported: Matrix runs on SQLite only");
        };
        let eval_ledger = EvalLedger::open(main.durable_database_path()).await?;
        #[cfg(any(test, feature = "test-support"))]
        let origins = {
            let origins = Arc::<crate::file_origin::Origins>::default();
            origins.seeded_main.store(main.seeded, Ordering::Relaxed);
            origins
        };
        Ok(Self {
            backend,
            passkey_storage: Arc::default(),
            cardea_v4_subject: None,
            project_environment_floor: std::sync::Arc::default(),
            reset_timers: std::sync::Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            origins,
            #[cfg(not(any(test, feature = "test-support")))]
            origins: std::sync::Arc::default(),
            ledger_images: std::sync::Arc::default(),
            library: std::sync::Arc::default(),
            transcripts: std::sync::Arc::default(),
            translations: std::sync::Arc::default(),
            acknowledgements: std::sync::Arc::default(),
            incidents: std::sync::Arc::default(),
            moved: std::sync::Arc::default(),
            #[cfg(any(test, feature = "test-support"))]
            advance_policy: std::sync::Arc::default(),
            portolan: std::sync::Arc::default(),
            agent_use: std::sync::Arc::default(),
            observed_storage_metrics: Arc::new(StoreObservation {
                eval_ledger: Some(eval_ledger),
                ..StoreObservation::default()
            }),
        })
    }

    pub fn set_evals_mode(&self, mode: EvalsMode) {
        self.observed_storage_metrics
            .evals_mode
            .store(mode as u8, Ordering::Relaxed);
    }

    #[must_use]
    pub fn evals_mode(&self) -> EvalsMode {
        match self
            .observed_storage_metrics
            .evals_mode
            .load(Ordering::Relaxed)
        {
            n if n == EvalsMode::Monitor as u8 => EvalsMode::Monitor,
            n if n == EvalsMode::Full as u8 => EvalsMode::Full,
            _ => EvalsMode::Off,
        }
    }

    /// Whether this process has copied the cache events of the main database.
    pub(super) fn cache_events_copied(&self) -> &tokio::sync::OnceCell<()> {
        &self.observed_storage_metrics.cache_events_copied
    }

    /// The same for the facts of turns.
    pub(super) fn turn_facts_copied(&self) -> &tokio::sync::OnceCell<()> {
        &self.observed_storage_metrics.turn_facts_copied
    }

    pub(super) fn turn_cache_backfill(&self) -> &parking_lot::Mutex<BackfillState> {
        &self.observed_storage_metrics.turn_cache_backfill
    }

    /// Where to read the facts of turns, for `main`. A Store that only reads has no
    /// ledger, and opens the file when this is asked.
    pub(super) async fn facts_beside(&self, main: &sqlx::SqlitePool) -> Result<&sqlx::SqlitePool> {
        if let Ok(ledger) = self.eval_ledger() {
            return Ok(ledger.readers());
        }
        self.observed_storage_metrics
            .facts_beside
            .get_or_try_init(|| async {
                sqlite::read_beside(main.connect_options().get_filename()).await
            })
            .await
    }

    pub(super) fn eval_ledger(&self) -> Result<&EvalLedger> {
        self.observed_storage_metrics
            .eval_ledger
            .as_ref()
            .ok_or_else(|| anyhow::anyhow!("store opened without an eval ledger"))
    }

    pub(super) async fn migrate_eval_ledger(&self) -> Result<()> {
        if let Ok(ledger) = self.eval_ledger() {
            ledger.migrate().await?;
        }
        Ok(())
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn close_for_test(&self) {
        let backend = self.sqlite();
        if let Ok(ledger) = self.eval_ledger() {
            ledger.close().await;
        }
        if let Some(readers) = &backend.reservations {
            tokio::join!(backend.pool.close(), readers.close());
        } else {
            backend.pool.close().await;
        }
    }
}

macro_rules! read_ledger {
    ($ledger:expr, |$pool:ident| $body:expr) => {{
        let $pool = $ledger.readers();
        $body
    }};
}

macro_rules! write_ledger {
    ($store:expr, |$tx:ident| $body:block) => {{
        use crate::store::observed_sql as sql;

        let ledger = $store.eval_ledger()?;
        let mut $tx = sql::immediate(ledger.writer(), "eval_ledger").await?;
        let result = $body;
        sql::commit($tx).await?;
        result
    }};
}

pub(super) use read_ledger;
use write_ledger;
