//! Shadow planner cache events. This module has no prompt or provider client.
mod collector;
mod history;
mod model;
pub use history::CacheObservation;
#[cfg(test)]
mod tests;

pub use collector::{Capture, enqueue, run};
pub use model::{Attempt, Binding, Delegation, UPDATE};

use super::{
    StorageBackend, Store,
    ledger_place::from_place,
    managed_calls::ledger::{CallTables, reads},
    notices::watches::{self, WatchTables},
};
use crate::store::observed_sql as sql;
use anyhow::Result;
use serde_json::Value;

pub const DAY_MS: i64 = 86_400_000;
pub const RETENTION_MS: i64 = 30 * DAY_MS;
pub const REPORT_LIMIT: i64 = 10_000;

#[derive(sqlx::FromRow)]
pub struct CacheEvent {
    pub session_id: String,
    pub agent_no: i32,
    pub event_id: String,
    pub owner_user_id: String,
    pub provider: String,
    pub account_id: String,
    pub native_session_id: Option<String>,
    pub turn_id: Option<String>,
    pub at_ms: i64,
    pub kind: String,
    pub payload: String,
}

impl Binding {
    fn event(&self, id: &str, kind: &str, at_ms: i64, payload: &Value) -> CacheEvent {
        CacheEvent {
            session_id: self.session.clone(),
            agent_no: self.agent_no,
            event_id: id.to_owned(),
            owner_user_id: self.owner.clone(),
            provider: self.provider.clone(),
            account_id: self.account.clone(),
            native_session_id: self.native.clone(),
            turn_id: None,
            at_ms,
            kind: kind.to_owned(),
            payload: payload.to_string(),
        }
    }
}

const COLUMNS: &str = "session_id,event_id,owner_user_id,provider,account_id,native_session_id,turn_id,at_ms,kind,payload";

pub async fn prune(store: &Store) {
    if let Err(error) = store
        .prune_cache_events(chrono::Utc::now().timestamp_millis())
        .await
    {
        tracing::warn!(%error, "planner cache retention failed");
    }
}

impl Store {
    async fn record_cache_events(&self, events: &[CacheEvent]) -> Result<()> {
        let sql = format!(
            "INSERT INTO session_cache_events ({COLUMNS},agent_no) VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11) \
             ON CONFLICT (session_id,event_id,kind) DO NOTHING"
        );
        macro_rules! write {
            ($pool:expr) => {{
                let mut tx = sql::begin(&$pool).await?;
                for event in events {
                    sql::query(&sql)
                        .bind(&event.session_id)
                        .bind(&event.event_id)
                        .bind(&event.owner_user_id)
                        .bind(&event.provider)
                        .bind(&event.account_id)
                        .bind(&event.native_session_id)
                        .bind(&event.turn_id)
                        .bind(event.at_ms)
                        .bind(&event.kind)
                        .bind(&event.payload)
                        .bind(event.agent_no)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
            }};
        }
        match &self.backend {
            StorageBackend::Postgres(db) => write!(db.pool),
            StorageBackend::Sqlite(db) => write!(db.pool),
        }
        for event in events {
            tracing::info!(event_name = signal_codes::SignalCode::CowboyCacheHeartbeatShadow.as_str(), kind = %event.kind,
                session = %event.session_id, event_id = %event.event_id, provider = %event.provider,
                account = %event.account_id, at_ms = event.at_ms, evidence = %event.payload);
        }
        Ok(())
    }

    pub async fn heartbeat_events(
        &self,
        owner: &str,
        session: Option<&str>,
        from: i64,
        to: i64,
    ) -> Result<Vec<CacheEvent>> {
        let (scope, limit) = if session.is_some() {
            ("AND session_id=$4", "$5")
        } else {
            ("", "$4")
        };
        let sql = format!(
            "SELECT {COLUMNS},COALESCE(agent_no,1) AS agent_no FROM session_cache_events WHERE owner_user_id=$1 AND at_ms BETWEEN $2 AND $3 \
             {scope} ORDER BY at_ms DESC,session_id,event_id,kind LIMIT {limit}"
        );
        macro_rules! read {
            ($pool:expr) => {{
                let query = sql::query_as(&sql).bind(owner).bind(from).bind(to);
                let query = if let Some(session) = session {
                    query.bind(session)
                } else {
                    query
                };
                query.bind(REPORT_LIMIT + 1).fetch_all(&$pool).await?
            }};
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        })
    }

    async fn cache_requests(
        &self,
        binding: &Binding,
        from: i64,
        to: i64,
        descending: bool,
        limit: i64,
    ) -> Result<Vec<Attempt>> {
        let direction = if descending { "DESC" } else { "ASC" };
        let sql = format!(
            "SELECT payload FROM session_cache_events WHERE session_id=$1 AND owner_user_id=$2 \
                   AND provider=$3 AND account_id=$4 AND kind='request_observed' AND at_ms BETWEEN $5 AND $6 \
                   AND COALESCE(agent_no,1)=$8 AND event_id LIKE 'attempt:%' ORDER BY at_ms {direction},event_id LIMIT $7"
        );
        macro_rules! read {
            ($pool:expr) => {
                sql::query_scalar::<_, String>(&sql)
                    .bind(&binding.session)
                    .bind(&binding.owner)
                    .bind(&binding.provider)
                    .bind(&binding.account)
                    .bind(from)
                    .bind(to)
                    .bind(limit)
                    .bind(binding.agent_no)
                    .fetch_all(&$pool)
                    .await?
            };
        }
        let payloads = match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        };
        Ok(payloads
            .iter()
            .map(|raw| serde_json::from_str(raw))
            .collect::<Result<_, _>>()?)
    }

    async fn previous_cache_request(
        &self,
        binding: &Binding,
        before: i64,
    ) -> Result<Option<Attempt>> {
        Ok(self
            .cache_requests(
                binding,
                before.saturating_sub(RETENTION_MS),
                before - 1,
                true,
                1,
            )
            .await?
            .into_iter()
            .next())
    }

    async fn first_cache_request(&self, binding: &Binding, turn: &str) -> Result<Option<Attempt>> {
        let sql = "SELECT payload FROM session_cache_events WHERE session_id=$1 AND turn_id=$2
                   AND owner_user_id=$3 AND provider=$4 AND account_id=$5 AND COALESCE(agent_no,1)=$6 AND event_id LIKE 'attempt:%'
                   ORDER BY at_ms,event_id LIMIT 2";
        macro_rules! read {
            ($pool:expr) => {
                sql::query_scalar::<_, String>(sql)
                    .bind(&binding.session)
                    .bind(turn)
                    .bind(&binding.owner)
                    .bind(&binding.provider)
                    .bind(&binding.account)
                    .bind(binding.agent_no)
                    .fetch_all(&$pool)
                    .await?
            };
        }
        let rows = match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        };
        let mut attempts = rows.iter().map(|row| serde_json::from_str::<Attempt>(row));
        let first = attempts.next().transpose()?;
        let next = attempts.next().transpose()?;
        Ok(first.filter(|first| {
            binding.native.as_deref() == Some(&first.native)
                && first.index == Some(1)
                && next.is_none_or(|next| next.start_ms > first.start_ms)
        }))
    }

    async fn auxiliary_cache_activity(
        &self,
        binding: &Binding,
        prior: &Attempt,
        next: &Attempt,
    ) -> Result<bool> {
        let sql = "SELECT 1 FROM session_cache_events WHERE session_id=$1 AND owner_user_id=$2
             AND provider=$3 AND account_id=$4 AND kind='request_observed'
             AND native_session_id=$5 AND at_ms>$6 AND at_ms<$7 AND COALESCE(agent_no,1)=$8 AND event_id LIKE 'aux:%' LIMIT 1";
        macro_rules! read {
            ($pool:expr) => {
                sql::query_scalar::<_, i32>(sql)
                    .bind(&binding.session)
                    .bind(&binding.owner)
                    .bind(&binding.provider)
                    .bind(&binding.account)
                    .bind(&prior.native)
                    .bind(prior.start_ms)
                    .bind(next.start_ms)
                    .bind(binding.agent_no)
                    .fetch_optional(&$pool)
                    .await?
                    .is_some()
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        })
    }

    async fn cache_retention_for_request(
        &self,
        binding: &Binding,
        request: &Attempt,
    ) -> Result<Option<i64>> {
        if let Some(ttl) = request.retention_ms() {
            return Ok(Some(ttl));
        }
        let history = self
            .cache_requests(
                binding,
                request.start_ms.saturating_sub(DAY_MS),
                request.start_ms - 1,
                true,
                64,
            )
            .await?;
        let mut next = request;
        let mut suffix_ttl = None;
        for prior in &history {
            if !model::invalidations(prior, next).is_empty()
                || model::classify(prior, next) != "warm"
            {
                break;
            }
            if next.write != Some(0) {
                let Some(ttl) = next.write_retention_ms() else {
                    return Ok(None);
                };
                if suffix_ttl.is_some_and(|expected| expected != ttl) {
                    return Ok(None);
                }
                suffix_ttl = Some(ttl);
            }
            if let Some(ttl) = prior.retention_ms() {
                return Ok(suffix_ttl
                    .is_none_or(|expected| expected == ttl)
                    .then_some(ttl));
            }
            next = prior;
        }
        Ok(None)
    }

    pub(in crate::store) async fn cache_open_peer_watch(
        &self,
        session: &str,
        owner: &str,
    ) -> Result<bool> {
        let of = (session.to_owned(), owner.to_owned());
        from_place!(
            self,
            WatchTables,
            self.cache_open_peer_watch_in_main(session, owner).await,
            move |db| {
                let waits = watches::of(db, &of.0)?;
                Ok(waits
                    .iter()
                    .any(|one| one.owner.as_deref() == Some(&of.1) && one.is_open()))
            }
        )
    }

    async fn cache_open_peer_watch_in_main(&self, session: &str, owner: &str) -> Result<bool> {
        let sql =
            "SELECT 1 FROM peer_watches WHERE sender=$1 AND owner=$2 AND terminal IS NULL LIMIT 1";
        macro_rules! read {
            ($pool:expr) => {
                sql::query_scalar::<_, i32>(sql)
                    .bind(session)
                    .bind(owner)
                    .fetch_optional(&$pool)
                    .await?
                    .is_some()
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        })
    }

    pub(in crate::store) async fn cache_open_notified_call(&self, session: &str) -> Result<bool> {
        let parent = session.to_owned();
        from_place!(
            self,
            CallTables,
            self.cache_open_notified_call_in_main(session).await,
            move |db| reads::expects_notice(db, &parent)
        )
    }

    async fn cache_open_notified_call_in_main(&self, session: &str) -> Result<bool> {
        let sql = "SELECT 1 FROM managed_agent_calls WHERE parent_session_id=$1
                   AND request_notify_parent=TRUE AND dismissed=FALSE
                   AND state IN ('queued','starting','running','waiting_input','stopping') LIMIT 1";
        macro_rules! read {
            ($pool:expr) => {
                sql::query_scalar::<_, i32>(sql)
                    .bind(session)
                    .fetch_optional(&$pool)
                    .await?
                    .is_some()
            };
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => read!(db.pool),
            StorageBackend::Sqlite(db) => read!(db.pool),
        })
    }

    pub async fn prune_cache_events(&self, now: i64) -> Result<u64> {
        let sql = "DELETE FROM session_cache_events WHERE at_ms < $1";
        let cutoff = now.saturating_sub(RETENTION_MS);
        let result = match &self.backend {
            StorageBackend::Postgres(db) => sql::query(sql)
                .bind(cutoff)
                .execute(&db.pool)
                .await?
                .rows_affected(),
            StorageBackend::Sqlite(db) => sql::query(sql)
                .bind(cutoff)
                .execute(&db.pool)
                .await?
                .rows_affected(),
        };
        Ok(result)
    }
}
