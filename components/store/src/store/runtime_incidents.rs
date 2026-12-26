//! Incidents of sessions, Machines and the Controller: every statement that
//! reads or writes only `runtime_incidents`.

use anyhow::{Context as _, Result};

mod best_effort;
mod ledger;
mod with_rows;

pub(super) use best_effort::Incidents;
pub(super) use ledger::SignalTables;
pub(crate) use with_rows::store as store_with_rows;
pub use with_rows::{IncidentChange, RowIncident};

use super::ledger_place::Stay;
use super::{
    DiagnosticLogFilter, DiagnosticLogSummary, PostgresStorage, RuntimeIncident,
    RuntimeIncidentWrite, SqliteStorage, Store, observed_sql as sql, strip_nul, strip_nul_str,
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
        let place = self.stay::<SignalTables>().await?;
        if let Some(home) = place.home() {
            return ledger::received(home, since, through, after, limit).await;
        }
        Ok(sql::query_as(
                "SELECT id, i.received_at_ms AS received_ms, i.occurred_at_ms AS occurred_ms,
                        classification, session_id, machine_id
                 FROM runtime_incidents i
                 WHERE i.received_at_ms >= $1 AND i.received_at_ms <= $2 AND (i.received_at_ms, id) > ($3, $4)
                 ORDER BY received_ms, id LIMIT $5",
            )
                .bind(since)
                .bind(through)
                .bind(after.0)
                .bind(after.1)
                .bind(limit)
                .fetch_all(&self.sqlite().pool)
                .await?)
    }

    pub async fn upsert_runtime_incident(&self, incident: &RuntimeIncidentWrite) -> Result<()> {
        let place = self.stay::<SignalTables>().await?;
        self.upsert_incident_at(&place, incident).await
    }

    async fn upsert_incident_at(
        &self,
        place: &Stay<'_>,
        incident: &RuntimeIncidentWrite,
    ) -> Result<()> {
        if let Some(home) = place.home() {
            let machine = match &incident.session_id {
                Some(session) if incident.machine_id.is_none() => {
                    self.machine_of_session(session).await?
                }
                _ => None,
            };
            return ledger::upsert(home, incident, machine).await;
        }
        let mut detail = incident.detail.clone();
        strip_nul(&mut detail);
        let id = strip_nul_str(&incident.id);
        let mut connection = sql::acquire(&self.sqlite().pool)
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

    /// End the active incidents of the session that began before its event
    /// `seq`. The event can come again, and a crash after it is still open.
    pub async fn recover_runtime_incident(
        &self,
        session_id: &str,
        seq: u64,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        let place = self.stay::<SignalTables>().await?;
        self.recover_incident_at(&place, session_id, seq, recovered_at_ms, outcome)
            .await
    }

    async fn recover_incident_at(
        &self,
        place: &Stay<'_>,
        session_id: &str,
        seq: u64,
        recovered_at_ms: i64,
        outcome: &str,
    ) -> Result<u64> {
        let seq = i64::try_from(seq).context("the sequence of a recovery")?;
        if let Some(home) = place.home() {
            return ledger::recover(home, session_id, seq, recovered_at_ms, outcome).await;
        }
        let result = sql::query(
            "UPDATE runtime_incidents SET state = 'recovered', recovered_at_ms = ?2, \
             recovery_outcome = ?3, updated_at_ms = ?4 WHERE session_id = ?1 \
             AND source = 'controller' AND state = 'active' \
             AND coalesce(json_extract(detail, '$.lifecycle_seq'), -1) < ?5",
        )
        .bind(session_id)
        .bind(recovered_at_ms)
        .bind(outcome)
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(seq)
        .execute(&self.sqlite().pool)
        .await
        .with_context(|| format!("recover SQLite runtime incident for {session_id}"))?;
        Ok(result.rows_affected())
    }

    pub async fn runtime_incidents(&self, limit: i64) -> Result<Vec<RuntimeIncident>> {
        let place = self.stay::<SignalTables>().await?;
        if let Some(home) = place.home() {
            return ledger::newest(home, limit.clamp(1, 500)).await;
        }
        sql::query_as(
            "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, state, \
             summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
             FROM runtime_incidents ORDER BY occurred_at_ms DESC LIMIT ?1",
        )
        .bind(limit.clamp(1, 500))
        .fetch_all(&self.sqlite().pool)
        .await
        .context("SELECT SQLite runtime incidents")
    }

    async fn machine_of_session(&self, session: &str) -> Result<Option<String>> {
        const QUERY: &str = "SELECT machine_id FROM sessions WHERE id=$1";
        let query = sql::query_scalar(QUERY).bind(session);
        Ok(query.fetch_optional(&self.sqlite().pool).await?)
    }

    pub(super) async fn diagnostic_logs_of(
        &self,
        filter: &DiagnosticLogFilter,
    ) -> Result<Vec<DiagnosticLogSummary>> {
        let place = self.stay::<SignalTables>().await?;
        let home = place.home();
        let db = self.sqlite();
        let (since, until) = (filter.since_ms, filter.until_ms);
        let incidents = match home {
            Some(home) => ledger::between(home, since, until).await?,
            None => db.runtime_incidents_between(since, until).await?,
        };
        db.diagnostic_logs(filter, incidents).await
    }

    /// An incident in the ledger, `None` if the main Store has them.
    pub(super) async fn moved_incident(&self, id: &str) -> Result<Option<Option<RuntimeIncident>>> {
        let place = self.stay::<SignalTables>().await?;
        Ok(match place.home() {
            Some(home) => Some(ledger::one(home, id).await?),
            None => None,
        })
    }
}

// Still used by the diagnostic detail reader in store.rs.
impl PostgresStorage {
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
    async fn runtime_incidents_between(
        &self,
        since_ms: i64,
        until_ms: i64,
    ) -> Result<Vec<RuntimeIncident>> {
        sql::query_as(
            "SELECT id, occurred_at_ms, updated_at_ms, source, classification, severity, state, \
             summary, fingerprint, session_id, client_id, machine_id, trace_id, build, \
             evidence_start_ms, evidence_end_ms, detail, recovered_at_ms, recovery_outcome \
             FROM runtime_incidents WHERE occurred_at_ms BETWEEN ?1 AND ?2",
        )
        .bind(since_ms)
        .bind(until_ms)
        .fetch_all(&self.pool)
        .await
        .context("load SQLite runtime diagnostics")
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
