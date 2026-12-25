//! Durable Controller-side prompt and steer dispatch origins (C-auth).
//!
//! Every prompt or steer handed off by the Controller records its computed
//! dispatch origin and initiating trigger keyed by `(session_id, cmid)` before
//! reaching a worker. Rows are immutable once written (`ON CONFLICT DO NOTHING`)
//! so retries or replays can never alter recorded provenance.

use crate::store::observed_sql as sql;
use std::collections::HashMap;

use anyhow::{Context as _, Result};

use super::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    session_work::{MovedWork, work_purge_guards},
};
use crate::prompt_origin::{DeliveryOrigin, PromptDispatchRecord};

/// Default per-session hot dispatch rows hydrated into Hub on startup.
pub const STARTUP_HYDRATE_PER_SESSION: i64 = 256;
/// Grace window before sweeping `prompt_dispatches` rows whose session has no
/// matching row in `sessions`, protecting brand-new sessions whose
/// `StoreWrite::InsertSession` is still in the write-behind queue.
pub const ORPHAN_GRACE_MS: i64 = 3_600_000;

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

fn decode_record(
    session_id: String,
    cmid: String,
    origin_json: &str,
    trigger_json: &str,
    dispatched_at_ms: i64,
    undelivered_retired: i64,
    dispatch_seq: i64,
) -> Result<PromptDispatchRecord> {
    let origin: DeliveryOrigin =
        serde_json::from_str(origin_json).context("decode prompt_dispatches.origin")?;
    let trigger: DeliveryOrigin =
        serde_json::from_str(trigger_json).context("decode prompt_dispatches.trigger_origin")?;
    Ok(PromptDispatchRecord {
        session_id,
        cmid,
        origin,
        trigger,
        dispatched_at_ms,
        undelivered_retired: undelivered_retired != 0,
        dispatch_seq,
    })
}

impl Store {
    /// Record an immutable dispatch origin row before handing a prompt or steer
    /// to a worker. First write for `(session_id, cmid)` wins.
    pub async fn record_prompt_dispatch(&self, record: &PromptDispatchRecord) -> Result<()> {
        let _ = self.record_prompt_dispatch_inserted(record).await?;
        Ok(())
    }

    /// Record an immutable dispatch origin row and verify that any pre-existing
    /// row for `(session_id, cmid)` carries identical `(origin, trigger)`.
    /// Returns `Ok(true)` if inserted or identically matched, `Ok(false)` if an
    /// earlier dispatch already claimed this `(session_id, cmid)` under a
    /// different origin or trigger.
    pub async fn record_prompt_dispatch_if_compatible(
        &self,
        record: &PromptDispatchRecord,
    ) -> Result<bool> {
        if self.record_prompt_dispatch_inserted(record).await? {
            return Ok(true);
        }
        let existing = self
            .prompt_dispatch(&record.session_id, &record.cmid)
            .await?;
        let Some(row) = existing else {
            return Ok(false);
        };
        if row.origin != record.origin || row.undelivered_retired {
            return Ok(false);
        }
        // Keep origin and trigger immutable while advancing durable per-session
        // dispatch order (and monotonic timestamp) on a new send attempt (even
        // if the wall clock stepped backward), while leaving an identical
        // timestamp duplicate untouched.
        if record.dispatched_at_ms != row.dispatched_at_ms {
            dispatch!(
                self,
                touch_prompt_dispatch_timestamp_raw(
                    &record.session_id,
                    &record.cmid,
                    record.dispatched_at_ms,
                )
            )?;
        }
        Ok(true)
    }

    async fn record_prompt_dispatch_inserted(&self, record: &PromptDispatchRecord) -> Result<bool> {
        let origin =
            serde_json::to_string(&record.origin).context("encode prompt_dispatches.origin")?;
        let trigger = serde_json::to_string(&record.trigger)
            .context("encode prompt_dispatches.trigger_origin")?;
        let rows = dispatch!(
            self,
            record_prompt_dispatch_raw(
                &record.session_id,
                &record.cmid,
                &origin,
                &trigger,
                record.dispatched_at_ms,
            )
        )?;
        Ok(rows > 0)
    }

    /// Look up the recorded dispatch provenance for one `(session_id, cmid)`.
    pub async fn prompt_dispatch(
        &self,
        session_id: &str,
        cmid: &str,
    ) -> Result<Option<PromptDispatchRecord>> {
        let row = dispatch!(self, prompt_dispatch_raw(session_id, cmid))?;
        row.map(
            |(origin, trigger, dispatched_at_ms, retired, dispatch_seq)| {
                decode_record(
                    session_id.to_owned(),
                    cmid.to_owned(),
                    &origin,
                    &trigger,
                    dispatched_at_ms,
                    retired,
                    dispatch_seq,
                )
            },
        )
        .transpose()
    }

    /// True if `(session_id, cmid)` was already recorded in durable
    /// `prompt_dispatches` or persisted transcript `events` history, even after
    /// leaving Hub's bounded in-memory caches.
    pub async fn operation_id_used_in_history(&self, session_id: &str, cmid: &str) -> Result<bool> {
        if dispatch!(self, prompt_dispatched(session_id, cmid))? {
            return Ok(true);
        }
        self.prompt_echoed(session_id, cmid).await
    }

    /// Load up to `per_session_limit` newest dispatch records per active
    /// (non-deleted) session so the Hub starts warm after a Controller restart.
    pub async fn recent_prompt_dispatches(
        &self,
        per_session_limit: i64,
    ) -> Result<Vec<PromptDispatchRecord>> {
        let rows = dispatch!(self, recent_prompt_dispatches_raw(per_session_limit))?;
        let mut out = Vec::with_capacity(rows.len());
        for (session_id, cmid, origin, trigger, dispatched_at_ms, retired, dispatch_seq) in rows {
            match decode_record(
                session_id,
                cmid,
                &origin,
                &trigger,
                dispatched_at_ms,
                retired,
                dispatch_seq,
            ) {
                Ok(record) => out.push(record),
                Err(error) => {
                    tracing::warn!(%error, "skipping unreadable prompt_dispatches row on hydrate");
                }
            }
        }
        Ok(out)
    }

    /// Batch-fetch dispatch origins for a slice of `cmid`s in one session.
    /// Used when scanning historical transcript pages for turn budget or
    /// superagent causal evidence.
    pub async fn prompt_dispatches_by_cmids(
        &self,
        session_id: &str,
        cmids: &[String],
    ) -> Result<HashMap<String, DeliveryOrigin>> {
        if cmids.is_empty() {
            return Ok(HashMap::new());
        }
        let rows = dispatch!(self, prompt_dispatches_by_cmids_raw(session_id, cmids))?;
        let mut map = HashMap::with_capacity(rows.len());
        for (cmid, origin_json) in rows {
            let origin: DeliveryOrigin =
                serde_json::from_str(&origin_json).context("decode prompt_dispatches.origin")?;
            map.insert(cmid, origin);
        }
        Ok(map)
    }

    /// Whether a prompt of a person was handed to this session after `at_ms`.
    pub async fn person_wrote_after(&self, session_id: &str, at_ms: i64) -> Result<bool> {
        let origins = dispatch!(self, prompt_origins_after(session_id, at_ms))?;
        for origin in origins {
            let origin: DeliveryOrigin =
                serde_json::from_str(&origin).context("decode prompt_dispatches.origin")?;
            if origin.is_owner() {
                return Ok(true);
            }
        }
        Ok(false)
    }

    /// Delete `prompt_dispatches` belonging to soft-deleted sessions about to
    /// be hard-purged, under the same `session_work.blocks_purge` and Plugin
    /// uninstall guards as the purge itself. Scoped strictly to expired rows
    /// in `sessions` so a brand-new session whose `StoreWrite::InsertSession`
    /// has not flushed yet is never touched. `Store::purge_deleted` deletes
    /// dispatches inside its own transaction instead.
    pub async fn purge_prompt_dispatches_for_expired_sessions(
        &self,
        retention_days: i64,
    ) -> Result<()> {
        let now_ms = chrono::Utc::now().timestamp_millis();
        let moved = self.moved_work(None, now_ms).await?;
        dispatch!(
            self,
            purge_prompt_dispatches_for_expired_sessions_raw(retention_days, &moved)
        )
    }

    /// Sweep orphaned `prompt_dispatches` older than `grace_ms` whose session
    /// no longer exists (covering sessions purged between statements or failed
    /// `InsertSession` writes without touching freshly created unflushed rows).
    pub(super) async fn purge_orphaned_prompt_dispatches(&self, grace_ms: i64) -> Result<()> {
        let cutoff_ms = chrono::Utc::now()
            .timestamp_millis()
            .saturating_sub(grace_ms.max(0));
        dispatch!(self, purge_orphaned_prompt_dispatches_raw(cutoff_ms))
    }
}

macro_rules! shared_impl {
    ($backend:ty, $active_session:literal) => {
        impl $backend {
            async fn record_prompt_dispatch_raw(
                &self,
                session_id: &str,
                cmid: &str,
                origin: &str,
                trigger: &str,
                dispatched_at_ms: i64,
            ) -> Result<u64> {
                let res = sql::query(
                    "INSERT INTO prompt_dispatches \
                     (session_id, cmid, origin, trigger_origin, dispatched_at_ms, dispatch_seq) \
                     VALUES ($1, $2, $3, $4, $5, \
                       (SELECT COALESCE(MAX(dispatch_seq), 0) + 1 FROM prompt_dispatches WHERE session_id = $1)) \
                     ON CONFLICT (session_id, cmid) DO NOTHING",
                )
                .bind(session_id)
                .bind(cmid)
                .bind(origin)
                .bind(trigger)
                .bind(dispatched_at_ms)
                .execute(&self.pool)
                .await
                .with_context(|| format!("INSERT prompt_dispatches ({session_id}, {cmid})"))?;
                Ok(res.rows_affected())
            }

            async fn touch_prompt_dispatch_timestamp_raw(
                &self,
                session_id: &str,
                cmid: &str,
                dispatched_at_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "UPDATE prompt_dispatches \
                     SET dispatched_at_ms = CASE WHEN dispatched_at_ms < $3 THEN $3 ELSE dispatched_at_ms END, \
                         dispatch_seq = (SELECT COALESCE(MAX(dispatch_seq), 0) + 1 FROM prompt_dispatches WHERE session_id = $1) \
                     WHERE session_id = $1 AND cmid = $2",
                )
                .bind(session_id)
                .bind(cmid)
                .bind(dispatched_at_ms)
                .execute(&self.pool)
                .await
                .with_context(|| {
                    format!("UPDATE prompt_dispatches timestamp ({session_id}, {cmid})")
                })?;
                Ok(())
            }

            async fn prompt_dispatch_raw(
                &self,
                session_id: &str,
                cmid: &str,
            ) -> Result<Option<(String, String, i64, i64, i64)>> {
                sql::query_as(
                    "SELECT origin, trigger_origin, dispatched_at_ms, CAST(undelivered_retired AS BIGINT), CAST(dispatch_seq AS BIGINT) \
                     FROM prompt_dispatches \
                     WHERE session_id = $1 AND cmid = $2",
                )
                .bind(session_id)
                .bind(cmid)
                .fetch_optional(&self.pool)
                .await
                .with_context(|| format!("SELECT prompt_dispatches ({session_id}, {cmid})"))
            }

            async fn prompt_origins_after(
                &self,
                session_id: &str,
                at_ms: i64,
            ) -> Result<Vec<String>> {
                sql::query_scalar(
                    "SELECT DISTINCT origin FROM prompt_dispatches \
                     WHERE session_id = $1 AND dispatched_at_ms > $2 \
                       AND CAST(undelivered_retired AS BIGINT) = 0",
                )
                .bind(session_id)
                .bind(at_ms)
                .fetch_all(&self.pool)
                .await
                .with_context(|| format!("SELECT prompt_dispatches origins ({session_id})"))
            }

            async fn purge_orphaned_prompt_dispatches_raw(&self, cutoff_ms: i64) -> Result<()> {
                sql::query(
                    "DELETE FROM prompt_dispatches \
                     WHERE dispatched_at_ms <= $1 \
                     AND NOT EXISTS (SELECT 1 FROM sessions s WHERE s.id = prompt_dispatches.session_id)",
                )
                .bind(cutoff_ms)
                .execute(&self.pool)
                .await
                .context("purge orphaned prompt_dispatches")?;
                Ok(())
            }

            async fn recent_prompt_dispatches_raw(
                &self,
                per_session_limit: i64,
            ) -> Result<Vec<(String, String, String, String, i64, i64, i64)>> {
                sql::query_as(concat!(
                    "WITH ranked AS ( ",
                    "SELECT pd.session_id, pd.cmid, pd.origin, pd.trigger_origin, ",
                    "pd.dispatched_at_ms, CAST(pd.undelivered_retired AS BIGINT) AS undelivered_retired, ",
                    "CAST(pd.dispatch_seq AS BIGINT) AS dispatch_seq, ",
                    "ROW_NUMBER() OVER ( ",
                    "PARTITION BY pd.session_id ",
                    "ORDER BY pd.dispatch_seq DESC, pd.dispatched_at_ms DESC, pd.cmid DESC ",
                    ") AS rn ",
                    "FROM prompt_dispatches pd ",
                    "JOIN sessions s ON s.id = pd.session_id ",
                    "WHERE ",
                    $active_session,
                    " ) ",
                    "SELECT session_id, cmid, origin, trigger_origin, dispatched_at_ms, undelivered_retired, dispatch_seq ",
                    "FROM ranked WHERE rn <= $1 ",
                    "ORDER BY session_id, dispatch_seq ASC, dispatched_at_ms ASC, cmid ASC"
                ))
                .bind(per_session_limit)
                .fetch_all(&self.pool)
                .await
                .context("SELECT recent prompt_dispatches")
            }
        }
    };
}

shared_impl!(PostgresStorage, "s.deleted_at IS NULL");
shared_impl!(SqliteStorage, "s.deleted_at_ms IS NULL");

impl PostgresStorage {
    async fn purge_prompt_dispatches_for_expired_sessions_raw(
        &self,
        retention_days: i64,
        moved: &MovedWork,
    ) -> Result<()> {
        sql::query(&format!(
            "DELETE FROM prompt_dispatches WHERE session_id IN ( \
             SELECT id FROM sessions WHERE deleted_at IS NOT NULL \
             AND COALESCE(purge_after_at, deleted_at + make_interval(days => $1::int)) < now() \
             {})",
            work_purge_guards(moved)
        ))
        .bind(i32::try_from(retention_days).unwrap_or(3))
        .execute(&self.pool)
        .await
        .context("purge prompt_dispatches for expired sessions")?;
        Ok(())
    }

    async fn prompt_dispatches_by_cmids_raw(
        &self,
        session_id: &str,
        cmids: &[String],
    ) -> Result<Vec<(String, String)>> {
        sql::query_as(
            "SELECT cmid, origin FROM prompt_dispatches \
             WHERE session_id = $1 AND cmid = ANY($2)",
        )
        .bind(session_id)
        .bind(cmids)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT prompt_dispatches batch ({session_id})"))
    }

    async fn prompt_dispatched(&self, session_id: &str, cmid: &str) -> Result<bool> {
        let used: bool = sql::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM prompt_dispatches WHERE session_id = $1 AND cmid = $2)",
        )
        .bind(session_id)
        .bind(cmid)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("CHECK operation id history ({session_id}, {cmid})"))?;
        Ok(used)
    }
}

impl SqliteStorage {
    async fn purge_prompt_dispatches_for_expired_sessions_raw(
        &self,
        retention_days: i64,
        moved: &MovedWork,
    ) -> Result<()> {
        let retention_ms = retention_days.saturating_mul(86_400_000);
        sql::query(&format!(
            "DELETE FROM prompt_dispatches WHERE session_id IN ( \
             SELECT id FROM sessions WHERE deleted_at_ms IS NOT NULL \
             AND COALESCE(purge_after_at_ms, deleted_at_ms + ?1) <= ?2 \
             AND id NOT IN (SELECT value FROM json_each(?3)) \
             {})",
            work_purge_guards(moved)
        ))
        .bind(retention_ms)
        .bind(chrono::Utc::now().timestamp_millis())
        .bind(serde_json::to_string(&moved.keeps())?)
        .execute(&self.pool)
        .await
        .context("purge SQLite prompt_dispatches for expired sessions")?;
        Ok(())
    }

    async fn prompt_dispatches_by_cmids_raw(
        &self,
        session_id: &str,
        cmids: &[String],
    ) -> Result<Vec<(String, String)>> {
        let mut out = Vec::new();
        for chunk in cmids.chunks(200) {
            let placeholders = (0..chunk.len())
                .map(|idx| format!("?{}", idx + 2))
                .collect::<Vec<_>>()
                .join(", ");
            let sql = format!(
                "SELECT cmid, origin FROM prompt_dispatches \
                 WHERE session_id = ?1 AND cmid IN ({placeholders})"
            );
            let mut query = sql::query_as::<_, (String, String)>(&sql).bind(session_id);
            for cmid in chunk {
                query = query.bind(cmid);
            }
            let mut rows = query
                .fetch_all(&self.pool)
                .await
                .with_context(|| format!("SELECT SQLite prompt_dispatches batch ({session_id})"))?;
            out.append(&mut rows);
        }
        Ok(out)
    }

    async fn prompt_dispatched(&self, session_id: &str, cmid: &str) -> Result<bool> {
        let used: i64 = sql::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM prompt_dispatches WHERE session_id = ?1 AND cmid = ?2)",
        )
        .bind(session_id)
        .bind(cmid)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("CHECK SQLite operation id history ({session_id}, {cmid})"))?;
        Ok(used != 0)
    }
}

#[cfg(test)]
async fn expired_dispatch_purge_waits_for_any_agent_provider_uninstall_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    store
        .insert_session(&crate::store::fixtures::session("guarded"))
        .await
        .unwrap();
    crate::store::fixtures::advance_agent(&store, "guarded", 2, "claude-code", "default", None)
        .await;
    store.execute_for_test("INSERT INTO plugin_uninstall_operations(operation_id,service_id,machine_id,plugin_id,intent,intent_sha256,phase,created_at_ms,updated_at_ms) VALUES ('op','svc','hawk','codex','{}','digest','prepared',0,0)").await.unwrap();
    store.execute_for_test("INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,dispatched_at_ms) VALUES ('guarded','cmid','\"human\"','\"human\"',0)").await.unwrap();
    store.delete_session("guarded").await.unwrap();
    store
        .purge_prompt_dispatches_for_expired_sessions(-1)
        .await
        .unwrap();
    let count: i64 = match &store.backend {
        StorageBackend::Postgres(db) => sql::query_scalar("SELECT COUNT(*) FROM prompt_dispatches")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        StorageBackend::Sqlite(db) => sql::query_scalar("SELECT COUNT(*) FROM prompt_dispatches")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
    };
    assert_eq!(count, 1);
    store
        .execute_for_test(
            "UPDATE plugin_uninstall_operations SET phase='completed' WHERE operation_id='op'",
        )
        .await
        .unwrap();
    store
        .purge_prompt_dispatches_for_expired_sessions(-1)
        .await
        .unwrap();
    let count: i64 = match &store.backend {
        StorageBackend::Postgres(db) => sql::query_scalar("SELECT COUNT(*) FROM prompt_dispatches")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        StorageBackend::Sqlite(db) => sql::query_scalar("SELECT COUNT(*) FROM prompt_dispatches")
            .fetch_one(&db.pool)
            .await
            .unwrap(),
    };
    assert_eq!(count, 0);
}

#[cfg(test)]
#[tokio::test]
async fn expired_dispatch_purge_waits_for_any_agent_provider_uninstall() {
    expired_dispatch_purge_waits_for_any_agent_provider_uninstall_contract("sqlite::memory:").await;
}
#[cfg(test)]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_expired_dispatch_purge_waits_for_any_agent_provider_uninstall() {
    expired_dispatch_purge_waits_for_any_agent_provider_uninstall_contract(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
    )
    .await;
}

#[cfg(test)]
async fn dispatch_count(store: &Store, session_id: &str) -> i64 {
    let query = "SELECT COUNT(*) FROM prompt_dispatches WHERE session_id = $1";
    match &store.backend {
        StorageBackend::Postgres(db) => sql::query_scalar(query)
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .unwrap(),
        StorageBackend::Sqlite(db) => sql::query_scalar(query)
            .bind(session_id)
            .fetch_one(&db.pool)
            .await
            .unwrap(),
    }
}

#[cfg(test)]
async fn expired_dispatch_purge_is_atomic_with_session_purge_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    for id in ["purged", "blocked", "live"] {
        store
            .insert_session(&crate::store::fixtures::session(id))
            .await
            .unwrap();
        store.execute_for_test(&format!("INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,dispatched_at_ms) VALUES ('{id}','cmid','\"human\"','\"human\"',9000000000000)")).await.unwrap();
    }
    // Session-owned work (a pending wakeup) blocks hard purge, and with it
    // the purge of that session's dispatch provenance.
    store
        .execute_for_test(
            "INSERT INTO scheduled_wakeups (session_id, fire_at_ms, prompt) VALUES ('blocked', 1, 'w')",
        )
        .await
        .unwrap();
    store.delete_session("purged").await.unwrap();
    store.delete_session("blocked").await.unwrap();
    store
        .purge_prompt_dispatches_for_expired_sessions(-1)
        .await
        .unwrap();
    assert_eq!(dispatch_count(&store, "blocked").await, 1);
    assert_eq!(dispatch_count(&store, "purged").await, 0);
    store.execute_for_test("INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,dispatched_at_ms) VALUES ('purged','cmid','\"human\"','\"human\"',9000000000000)").await.unwrap();
    // `purge_deleted` deletes the exact purged set's dispatches in its own
    // transaction (no pre-pass), leaving blocked and live sessions intact.
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(dispatch_count(&store, "purged").await, 0);
    assert_eq!(dispatch_count(&store, "blocked").await, 1);
    assert_eq!(dispatch_count(&store, "live").await, 1);
    store
        .execute_for_test("DELETE FROM scheduled_wakeups WHERE session_id = 'blocked'")
        .await
        .unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(dispatch_count(&store, "blocked").await, 0);
    assert_eq!(dispatch_count(&store, "live").await, 1);
}

#[cfg(test)]
#[tokio::test]
async fn expired_dispatch_purge_is_atomic_with_session_purge() {
    expired_dispatch_purge_is_atomic_with_session_purge_contract("sqlite::memory:").await;
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_expired_dispatch_purge_is_atomic_with_session_purge() {
    expired_dispatch_purge_is_atomic_with_session_purge_contract(
        &std::env::var("COWBOY_TEST_POSTGRES_URL").unwrap(),
    )
    .await;
}

#[cfg(test)]
async fn only_a_later_prompt_of_a_person_counts_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let write = async |session: &str, cmid: &str, origin: DeliveryOrigin, at: i64| {
        let record = PromptDispatchRecord {
            session_id: session.into(),
            cmid: cmid.into(),
            trigger: origin.clone(),
            origin,
            dispatched_at_ms: at,
            undelivered_retired: false,
            dispatch_seq: 0,
        };
        store.record_prompt_dispatch(&record).await.unwrap();
    };
    write("s", "before", DeliveryOrigin::Owner, 100).await;
    write("s", "notice", DeliveryOrigin::peer("another"), 200).await;
    write("other", "after", DeliveryOrigin::Owner, 200).await;
    write("s", "retired", DeliveryOrigin::Owner, 200).await;
    store
        .execute_for_test(
            "UPDATE prompt_dispatches SET undelivered_retired = 1 WHERE cmid = 'retired'",
        )
        .await
        .unwrap();
    assert!(!store.person_wrote_after("s", 100).await.unwrap());
    write("s", "after", DeliveryOrigin::Owner, 101).await;
    assert!(store.person_wrote_after("s", 100).await.unwrap());
}

#[cfg(test)]
#[tokio::test]
async fn only_a_later_prompt_of_a_person_counts() {
    only_a_later_prompt_of_a_person_counts_contract("sqlite::memory:").await;
}

#[cfg(test)]
#[tokio::test]
#[ignore = "requires isolated PostgreSQL fixture; just test-postgres"]
async fn postgres_only_a_later_prompt_of_a_person_counts() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL").unwrap();
    only_a_later_prompt_of_a_person_counts_contract(&url).await;
}
