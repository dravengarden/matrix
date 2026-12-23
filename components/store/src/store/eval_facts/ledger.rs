use anyhow::{Context as _, Result, ensure};
use rand::{RngCore as _, rngs::OsRng};
use serde::{Deserialize, Serialize};
use serde_json::Value;

use super::{
    EVAL_HOUR_MS, EvalFact, EvalLedger, EvalSessionKey, canonical_json, is_lower_hex, is_token48,
    now_ms, read_ledger, write_ledger,
};
use crate::digest::hex_sha256;
use crate::store::{Store, observed_sql as sql, strip_nul_str};

const INSERT_FACT: &str = "INSERT INTO eval_facts (
    fact_id, family, schema_version, observed_at_ms, ingested_at_ms, lane,
    owner_user_id, session_id, session_created_at_ms, agent_no, session_origin,
    eval_trial_id, task_episode_id, turn_seq, provider, provider_version, model,
    effort, account_id, machine_id, execution_mode, workspace_key, release_set_digest,
    config_digest, dims, measures
) VALUES (
    $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14,
    $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25, $26
) ON CONFLICT (fact_id) DO NOTHING";

pub(super) const MARK_DIRTY: &str = "INSERT INTO eval_rollup_dirty (family, bucket_start_ms)
    VALUES ($1, $2) ON CONFLICT (family, bucket_start_ms) DO UPDATE SET bucket_start_ms = excluded.bucket_start_ms";

pub(super) fn hour_start(at_ms: i64) -> i64 {
    at_ms.saturating_sub(at_ms.rem_euclid(EVAL_HOUR_MS))
}

struct PreparedFact<'a> {
    fact: &'a EvalFact,
    dims: String,
    measures: String,
}

fn prepare(facts: &[EvalFact]) -> Result<Vec<PreparedFact<'_>>> {
    facts
        .iter()
        .map(|fact| {
            fact.validate()?;
            Ok(PreparedFact {
                fact,
                dims: serde_json::to_string(&fact.dims)?,
                measures: serde_json::to_string(&fact.measures)?,
            })
        })
        .collect()
}

fn text(value: Option<&str>) -> Option<std::borrow::Cow<'_, str>> {
    value.map(strip_nul_str)
}

macro_rules! insert_facts {
    ($tx:ident, $prepared:expr) => {{
        // Copies read the ledger in this order, so it is the time of the write.
        let ingested_at_ms = now_ms();
        let mut inserted = 0i64;
        let mut dirty = std::collections::BTreeSet::new();
        for PreparedFact {
            fact,
            dims,
            measures,
        } in $prepared
        {
            let env = &fact.envelope;
            let result = sql::query(INSERT_FACT)
                .bind(&fact.fact_id)
                .bind(fact.family.as_str())
                .bind(fact.schema_version)
                .bind(fact.observed_at_ms)
                .bind(ingested_at_ms)
                .bind(fact.lane.as_str())
                .bind(text(env.owner_user_id.as_deref()))
                .bind(text(env.session_id.as_deref()))
                .bind(env.session_created_at_ms)
                .bind(env.agent_no)
                .bind(&env.session_origin)
                .bind(text(env.eval_trial_id.as_deref()))
                .bind(text(env.task_episode_id.as_deref()))
                .bind(env.turn_seq)
                .bind(text(env.provider.as_deref()))
                .bind(text(env.provider_version.as_deref()))
                .bind(text(env.model.as_deref()))
                .bind(text(env.effort.as_deref()))
                .bind(text(env.account_id.as_deref()))
                .bind(text(env.machine_id.as_deref()))
                .bind(&env.execution_mode)
                .bind(&env.workspace_key)
                .bind(&env.release_set_digest)
                .bind(&env.config_digest)
                .bind(dims)
                .bind(measures)
                .execute(&mut *$tx)
                .await?;
            if result.rows_affected() == 1 {
                inserted += 1;
                dirty.insert((fact.family, hour_start(fact.observed_at_ms)));
            }
        }
        for (family, hour) in dirty {
            sql::query(MARK_DIRTY)
                .bind(family.as_str())
                .bind(hour)
                .execute(&mut *$tx)
                .await?;
        }
        inserted
    }};
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum EvalProjectorError {
    StoreUnavailable,
    SourceDecode,
    LedgerWrite,
    Timeout,
    Delivery,
    Other,
}

impl EvalProjectorError {
    #[must_use]
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::StoreUnavailable => "store_unavailable",
            Self::SourceDecode => "source_decode",
            Self::LedgerWrite => "ledger_write",
            Self::Timeout => "timeout",
            Self::Delivery => "delivery",
            Self::Other => "other",
        }
    }

    fn decode(value: &str) -> Self {
        match value {
            "store_unavailable" => Self::StoreUnavailable,
            "source_decode" => Self::SourceDecode,
            "ledger_write" => Self::LedgerWrite,
            "timeout" => Self::Timeout,
            "delivery" => Self::Delivery,
            _ => Self::Other,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EvalProjectorState {
    pub cursor: Value,
    pub rows_projected: i64,
    pub last_error_code: Option<EvalProjectorError>,
    pub updated_at_ms: i64,
}

type ProjectorRow = (String, i64, Option<String>, i64);

pub(super) fn decode_projector(
    (cursor, rows_projected, error, updated_at_ms): ProjectorRow,
) -> Result<EvalProjectorState> {
    Ok(EvalProjectorState {
        cursor: serde_json::from_str(&cursor).context("decoding eval projector cursor")?,
        rows_projected,
        last_error_code: error.as_deref().map(EvalProjectorError::decode),
        updated_at_ms,
    })
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EvalDigestKind {
    ReleaseSet,
    Config,
}

impl EvalDigestKind {
    fn as_str(self) -> &'static str {
        match self {
            Self::ReleaseSet => "release_set",
            Self::Config => "config",
        }
    }
}

impl Store {
    /// Insert validated facts and mark the hours affected by new rows.
    pub async fn insert_eval_facts(&self, facts: &[EvalFact]) -> Result<i64> {
        if !self.evals_mode().enabled() || facts.is_empty() {
            return Ok(0);
        }
        let prepared = prepare(facts)?;
        Ok(write_ledger!(self, |tx| { insert_facts!(tx, &prepared) }))
    }

    /// Each source group owns its checkpoint. Sources that produce the same
    /// fact family can use qualified keys such as `llm_request.claude_otlp`.
    pub async fn eval_projector_cursor(&self, family: &str) -> Result<Option<EvalProjectorState>> {
        let row: Option<ProjectorRow> = read_ledger!(self.eval_ledger()?, |pool| sql::query_as(
            "SELECT cursor, rows_projected, last_error_code, updated_at_ms
             FROM eval_projector_state WHERE family = $1"
        )
        .bind(family)
        .fetch_optional(pool)
        .await)?;
        row.map(decode_projector).transpose()
    }

    /// Advance a single-owner projector checkpoint and its facts atomically.
    /// `None` preserves the previous cursor when recording a failed pass.
    pub async fn advance_eval_projector(
        &self,
        family: &str,
        cursor: Option<&Value>,
        facts: &[EvalFact],
        error: Option<EvalProjectorError>,
    ) -> Result<i64> {
        if !self.evals_mode().enabled() {
            return Ok(0);
        }
        ensure!(is_token48(family), "invalid eval projector key");
        ensure!(
            cursor.is_some() || facts.is_empty(),
            "eval projector facts require a checkpoint"
        );
        let cursor = cursor.cloned().map(canonical_json).transpose()?;
        let prepared = prepare(facts)?;
        // In the error-only case, use JSON null when no previous row exists.
        // A projected JSON null, passed as Some(Value::Null), is explicit.
        Ok(write_ledger!(self, |tx| {
            let inserted = insert_facts!(tx, &prepared);
            sql::query(
                "INSERT INTO eval_projector_state (family, cursor, rows_projected, last_error_code, updated_at_ms)
                 VALUES ($1, COALESCE($2, 'null'), $3, $4, $5)
                 ON CONFLICT (family) DO UPDATE SET
                    cursor = COALESCE($2, eval_projector_state.cursor),
                    rows_projected = eval_projector_state.rows_projected + excluded.rows_projected,
                    last_error_code = excluded.last_error_code,
                    updated_at_ms = excluded.updated_at_ms"
            )
            .bind(family)
            .bind(cursor.as_deref())
            .bind(inserted)
            .bind(error.map(EvalProjectorError::as_str))
            .bind(now_ms())
            .execute(&mut *tx).await?;
            inserted
        }))
    }

    pub async fn eval_session_cursor(&self, session: &EvalSessionKey) -> Result<Option<i64>> {
        Ok(read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_scalar(
            "SELECT last_seq FROM eval_session_cursors WHERE session_id = $1 AND session_created_at_ms = $2"
        )
        .bind(strip_nul_str(&session.session_id))
        .bind(session.session_created_at_ms)
        .fetch_optional(pool)
        .await
        })?)
    }

    /// Pre-delete projection and reconciliation can race. A writer with an
    /// older (or already committed) sequence cannot regress the checkpoint.
    pub async fn advance_eval_session_cursor(
        &self,
        session: &EvalSessionKey,
        last_seq: i64,
        facts: &[EvalFact],
    ) -> Result<i64> {
        if !self.evals_mode().enabled() {
            return Ok(0);
        }
        ensure!(
            session.session_created_at_ms > 0 && last_seq >= 0,
            "invalid eval session checkpoint"
        );
        let prepared = prepare(facts)?;
        Ok(write_ledger!(self, |tx| {
            let advanced = sql::query(
                "INSERT INTO eval_session_cursors (session_id, session_created_at_ms, last_seq, updated_at_ms)
                 VALUES ($1, $2, $3, $4)
                 ON CONFLICT (session_id, session_created_at_ms) DO UPDATE SET
                    last_seq = excluded.last_seq, updated_at_ms = excluded.updated_at_ms
                 WHERE excluded.last_seq > eval_session_cursors.last_seq"
            )
            .bind(strip_nul_str(&session.session_id))
            .bind(session.session_created_at_ms)
            .bind(last_seq)
            .bind(now_ms())
            .execute(&mut *tx).await?;
            if advanced.rows_affected() == 0 {
                0
            } else {
                insert_facts!(tx, &prepared)
            }
        }))
    }

    pub async fn intern_eval_digest(&self, kind: EvalDigestKind, body: &Value) -> Result<String> {
        ensure!(
            self.evals_mode().enabled(),
            "evals ledger writes are disabled"
        );
        ensure!(body.is_object(), "eval digest body must be an object");
        let body = canonical_json(body.clone())?;
        let digest = hex_sha256(body.as_bytes());
        write_ledger!(self, |tx| {
            sql::query(
                "INSERT INTO eval_digests (digest, kind, body, first_seen_ms)
                 VALUES ($1, $2, $3, $4) ON CONFLICT (digest) DO NOTHING",
            )
            .bind(&digest)
            .bind(kind.as_str())
            .bind(&body)
            .bind(now_ms())
            .execute(&mut *tx)
            .await?;
        });
        Ok(digest)
    }

    /// Lazily mint a per-installation key. A competing initializer always
    /// reads back the winning key. Never replace a corrupt or existing key.
    pub async fn eval_user_text_hmac_key(&self) -> Result<[u8; 32]> {
        const SELECT: &str = "SELECT value FROM eval_meta WHERE key = 'user_text_hmac_key'";
        ensure!(
            self.evals_mode().enabled(),
            "evals ledger writes are disabled"
        );
        let existing: Option<String> =
            read_ledger!(self.eval_ledger()?, |pool| sql::query_scalar(SELECT)
                .fetch_optional(pool)
                .await)?;
        if let Some(existing) = existing {
            return decode_hmac_key(&existing);
        }
        let mut bytes = [0u8; 32];
        OsRng
            .try_fill_bytes(&mut bytes)
            .context("generating eval text HMAC key")?;
        let mut candidate = String::with_capacity(64);
        for byte in bytes {
            use std::fmt::Write as _;
            write!(candidate, "{byte:02x}").expect("writing to String cannot fail");
        }
        let stored: String = write_ledger!(self, |tx| {
            sql::query("INSERT INTO eval_meta (key, value) VALUES ('user_text_hmac_key', $1) ON CONFLICT (key) DO NOTHING")
                .bind(&candidate).execute(&mut *tx).await?;
            sql::query_scalar(SELECT).fetch_one(&mut *tx).await?
        });
        decode_hmac_key(&stored)
    }

    /// Every session a fact names, in order. The index starts with the
    /// session, so step from one session to the next instead of reading every
    /// fact: a session has hundreds of them.
    pub async fn eval_ledger_session_ids(&self) -> Result<Vec<String>> {
        const SESSIONS: &str = "WITH RECURSIVE named(id) AS (SELECT MIN(session_id) FROM eval_facts UNION ALL SELECT (SELECT MIN(session_id) FROM eval_facts WHERE session_id > named.id) FROM named WHERE named.id IS NOT NULL) SELECT id FROM named WHERE id IS NOT NULL";
        if self.observed_storage_metrics.eval_ledger.is_none() {
            return Ok(Vec::new());
        }
        Ok(read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_scalar(SESSIONS).fetch_all(pool).await
        })?)
    }

    /// Used by the event projector for repeat detection. The lookup is scoped
    /// to one session incarnation, and returns bare HMACs only.
    pub async fn eval_user_turn_text_keys(&self, session: &EvalSessionKey) -> Result<Vec<String>> {
        let rows: Vec<String> = read_ledger!(self.eval_ledger()?, |pool| {
            sql::query_scalar(
            "SELECT dims FROM eval_facts WHERE session_id = $1 AND session_created_at_ms = $2 AND family = 'user_turn'"
        )
        .bind(strip_nul_str(&session.session_id)).bind(session.session_created_at_ms)
        .fetch_all(pool).await
        })?;
        let mut keys = Vec::new();
        for row in rows {
            if let Some(key) = serde_json::from_str::<Value>(&row)?["text_key"].as_str() {
                keys.push(key.to_owned());
            }
        }
        Ok(keys)
    }
}

fn decode_hmac_key(value: &str) -> Result<[u8; 32]> {
    ensure!(is_lower_hex(value, 64), "invalid eval text HMAC key");
    let mut bytes = [0; 32];
    for (index, byte) in bytes.iter_mut().enumerate() {
        *byte = u8::from_str_radix(&value[index * 2..][..2], 16)?;
    }
    Ok(bytes)
}
