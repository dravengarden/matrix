//! Incidents of sessions, Machines and the Controller: every statement that
//! reads or writes only `runtime_incidents`. The joins of the diagnostic log
//! and of Evals stay with those.

use anyhow::{Context as _, Result};

use super::eval_sources::{millis, read_source};
use super::{
    PostgresStorage, RuntimeIncident, RuntimeIncidentWrite, SqliteStorage, StorageBackend, Store,
    observed_sql as sql, strip_nul, strip_nul_str,
};

fn merge_jsonb_values(
    existing: Option<serde_json::Value>,
    update: serde_json::Value,
) -> serde_json::Value {
    match (existing, update) {
        (None, update) => update,
        (Some(serde_json::Value::Object(mut existing)), serde_json::Value::Object(update)) => {
            existing.extend(update);
            serde_json::Value::Object(existing)
        }
        (Some(serde_json::Value::Array(mut existing)), serde_json::Value::Array(update)) => {
            existing.extend(update);
            serde_json::Value::Array(existing)
        }
        (Some(serde_json::Value::Array(mut existing)), update) => {
            existing.push(update);
            serde_json::Value::Array(existing)
        }
        (Some(existing), serde_json::Value::Array(mut update)) => {
            update.insert(0, existing);
            serde_json::Value::Array(update)
        }
        (Some(existing), update) => serde_json::Value::Array(vec![existing, update]),
    }
}

macro_rules! dispatch_storage {
    ($store:expr, $method:ident($($argument:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(backend) => backend.$method($($argument),*).await,
            StorageBackend::Sqlite(backend) => backend.$method($($argument),*).await,
        }
    };
}

/// What Evals counts of an incident.
#[derive(sqlx::FromRow)]
pub struct ReceivedIncident {
    pub id: String,
    pub received_ms: i64,
    pub occurred_ms: i64,
    pub classification: String,
    pub session_id: Option<String>,
    pub machine_id: Option<String>,
}

impl Store {
    /// Incidents received in a time range, in the order of receipt, after the
    /// last one of the page before.
    pub async fn incidents_received(
        &self,
        since: i64,
        through: i64,
        after: (i64, &str),
        limit: i64,
    ) -> Result<Vec<ReceivedIncident>> {
        Ok(read_source!(self, |pool, postgres| {
            let received = millis("i.received_at", postgres);
            let occurred = millis("i.occurred_at", postgres);
            let query = format!(
                "SELECT id, {received} AS received_ms, {occurred} AS occurred_ms,
                        classification, session_id, machine_id
                 FROM runtime_incidents i
                 WHERE {received} >= $1 AND {received} <= $2 AND ({received}, id) > ($3, $4)
                 ORDER BY received_ms, id LIMIT $5",
            );
            sql::query_as(&query)
                .bind(since)
                .bind(through)
                .bind(after.0)
                .bind(after.1)
                .bind(limit)
                .fetch_all(pool)
                .await
        })?)
    }

    pub async fn upsert_runtime_incident(&self, incident: &RuntimeIncidentWrite) -> Result<()> {
        dispatch_storage!(self, upsert_runtime_incident(incident))
    }

    pub async fn recover_runtime_incident(
        &self,
        session_id: &str,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        dispatch_storage!(
            self,
            recover_runtime_incident(session_id, recovered_at_ms, outcome)
        )
    }

    pub async fn runtime_incidents(&self, limit: i64) -> Result<Vec<RuntimeIncident>> {
        dispatch_storage!(self, runtime_incidents(limit))
    }
}

impl PostgresStorage {
    /// Insert an incident idempotently. Raw evidence is retained in local logs;
    /// this row is the durable index and recovery record.
    pub(super) async fn upsert_runtime_incident(
        &self,
        incident: &RuntimeIncidentWrite,
    ) -> Result<()> {
        let mut detail = incident.detail.clone();
        strip_nul(&mut detail);
        sql::query(
            "INSERT INTO runtime_incidents (id, occurred_at, source, classification, severity, \
             state, summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start, evidence_end, detail) VALUES ( \
             $1, to_timestamp($2::double precision / 1000), $3, $4, $5, $6, $7, $8, $9, $10, \
             COALESCE($11, (SELECT machine_id FROM sessions WHERE id = $9)), \
             $12, $13, to_timestamp($14::double precision / 1000), \
             to_timestamp($15::double precision / 1000), $16) \
             ON CONFLICT (id) DO UPDATE SET updated_at = now(), \
             evidence_end = GREATEST(runtime_incidents.evidence_end, EXCLUDED.evidence_end), \
             detail = runtime_incidents.detail || EXCLUDED.detail",
        )
        .bind(strip_nul_str(&incident.id).as_ref())
        .bind(incident.occurred_at_ms)
        .bind(strip_nul_str(&incident.source).as_ref())
        .bind(strip_nul_str(&incident.classification).as_ref())
        .bind(strip_nul_str(&incident.severity).as_ref())
        .bind(strip_nul_str(&incident.state).as_ref())
        .bind(strip_nul_str(&incident.summary).as_ref())
        .bind(strip_nul_str(&incident.fingerprint).as_ref())
        .bind(incident.session_id.as_deref())
        .bind(incident.client_id.as_deref())
        .bind(incident.machine_id.as_deref())
        .bind(incident.trace_id.as_deref())
        .bind(incident.build.as_deref())
        .bind(incident.evidence_start_ms)
        .bind(incident.evidence_end_ms)
        .bind(detail)
        .execute(&self.pool)
        .await
        .context("UPSERT runtime incident")?;
        Ok(())
    }

    /// Mark every active controller runtime incident for a session as recovered.
    /// Terminal failed-turn and command-error records remain immutable evidence.
    pub(super) async fn recover_runtime_incident(
        &self,
        session_id: &str,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        let done = sql::query(
            "UPDATE runtime_incidents SET state = 'recovered', \
             recovered_at = to_timestamp($2::double precision / 1000), \
             recovery_outcome = $3, updated_at = now() WHERE session_id = $1 \
               AND source = 'controller' AND state = 'active'",
        )
        .bind(session_id)
        .bind(recovered_at_ms)
        .bind(outcome)
        .execute(&self.pool)
        .await
        .with_context(|| format!("recover runtime incident for {session_id}"))?;
        Ok(done.rows_affected())
    }

    /// Query recent incident summaries, newest first.
    pub(super) async fn runtime_incidents(&self, limit: i64) -> Result<Vec<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, (extract(epoch FROM occurred_at) * 1000)::bigint AS occurred_at_ms, \
             (extract(epoch FROM updated_at) * 1000)::bigint AS updated_at_ms, source, \
             classification, severity, state, summary, fingerprint, session_id, client_id, \
             machine_id, trace_id, build, \
             (extract(epoch FROM evidence_start) * 1000)::bigint AS evidence_start_ms, \
             (extract(epoch FROM evidence_end) * 1000)::bigint AS evidence_end_ms, detail, \
             (extract(epoch FROM recovered_at) * 1000)::bigint AS recovered_at_ms, \
             recovery_outcome FROM runtime_incidents ORDER BY occurred_at DESC LIMIT $1",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await
        .context("SELECT runtime incidents")
    }

    pub(super) async fn runtime_incident(&self, id: &str) -> Result<Option<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, (extract(epoch FROM occurred_at) * 1000)::bigint AS occurred_at_ms, \
                 (extract(epoch FROM updated_at) * 1000)::bigint AS updated_at_ms, source, \
                 classification, severity, state, summary, fingerprint, session_id, client_id, \
                 machine_id, trace_id, build, \
                 (extract(epoch FROM evidence_start) * 1000)::bigint AS evidence_start_ms, \
                 (extract(epoch FROM evidence_end) * 1000)::bigint AS evidence_end_ms, detail, \
                 (extract(epoch FROM recovered_at) * 1000)::bigint AS recovered_at_ms, \
                 recovery_outcome FROM runtime_incidents WHERE id = $1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .context("load runtime diagnostic detail")
    }
}

impl SqliteStorage {
    pub(super) async fn upsert_runtime_incident(
        &self,
        incident: &RuntimeIncidentWrite,
    ) -> Result<()> {
        let mut detail = incident.detail.clone();
        strip_nul(&mut detail);
        let id = strip_nul_str(&incident.id);
        let mut connection = sql::acquire(&self.pool)
            .await
            .context("acquire SQLite incident connection")?;
        let mut transaction = sql::immediate_conn(&mut connection, "runtime_incidents::upsert")
            .await
            .context("begin SQLite incident transaction")?;
        let existing = sql::query_scalar::<_, serde_json::Value>(
            "SELECT detail FROM runtime_incidents WHERE id = ?1",
        )
        .bind(id.as_ref())
        .fetch_optional(&mut *transaction)
        .await
        .context("load existing SQLite incident detail")?;
        let detail = merge_jsonb_values(existing, detail);
        let timestamp = chrono::Utc::now().timestamp_millis();
        sql::query(
            "INSERT INTO runtime_incidents (id, occurred_at_ms, source, classification, severity, \
             state, summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail) VALUES ( \
             ?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, \
             COALESCE(?11, (SELECT machine_id FROM sessions WHERE id = ?9)), \
             ?12, ?13, ?14, ?15, ?16) \
             ON CONFLICT (id) DO UPDATE SET updated_at_ms = ?17, \
             evidence_end_ms = max(runtime_incidents.evidence_end_ms, excluded.evidence_end_ms), \
             detail = excluded.detail",
        )
        .bind(id.as_ref())
        .bind(incident.occurred_at_ms)
        .bind(strip_nul_str(&incident.source).as_ref())
        .bind(strip_nul_str(&incident.classification).as_ref())
        .bind(strip_nul_str(&incident.severity).as_ref())
        .bind(strip_nul_str(&incident.state).as_ref())
        .bind(strip_nul_str(&incident.summary).as_ref())
        .bind(strip_nul_str(&incident.fingerprint).as_ref())
        .bind(incident.session_id.as_deref())
        .bind(incident.client_id.as_deref())
        .bind(incident.machine_id.as_deref())
        .bind(incident.trace_id.as_deref())
        .bind(incident.build.as_deref())
        .bind(incident.evidence_start_ms)
        .bind(incident.evidence_end_ms)
        .bind(detail)
        .bind(timestamp)
        .execute(&mut *transaction)
        .await
        .context("UPSERT SQLite runtime incident")?;
        sql::commit(transaction)
            .await
            .context("commit SQLite runtime incident")?;
        Ok(())
    }

    pub(super) async fn recover_runtime_incident(
        &self,
        session_id: &str,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        let result = sql::query(
            "UPDATE runtime_incidents SET state = 'recovered', recovered_at_ms = ?2, \
             recovery_outcome = ?3, updated_at_ms = ?4 WHERE session_id = ?1 \
             AND source = 'controller' AND state = 'active'",
        )
        .bind(session_id)
        .bind(recovered_at_ms)
        .bind(outcome)
        .bind(chrono::Utc::now().timestamp_millis())
        .execute(&self.pool)
        .await
        .with_context(|| format!("recover SQLite runtime incident for {session_id}"))?;
        Ok(result.rows_affected())
    }

    pub(super) async fn runtime_incidents(&self, limit: i64) -> Result<Vec<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, state, \
             summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
             FROM runtime_incidents ORDER BY occurred_at_ms DESC LIMIT ?1",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.pool)
        .await
        .context("SELECT SQLite runtime incidents")
    }

    pub(super) async fn runtime_incident(&self, id: &str) -> Result<Option<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, \
                 state, summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
                 evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
                 FROM runtime_incidents WHERE id = ?1",
        )
        .bind(id)
        .fetch_optional(&self.pool)
        .await
        .context("load SQLite runtime diagnostic detail")
    }
}

#[cfg(test)]
mod tests;
