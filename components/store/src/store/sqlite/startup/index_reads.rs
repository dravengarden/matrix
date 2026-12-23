//! The statements of the SQLite restore index. They do not depend on each
//! other, so Controller startup reads them side by side on a few connections.
//! Every other caller reads them one after another in one snapshot.

use super::*;
use sqlx::{Sqlite, SqliteConnection, pool::PoolConnection};

/// The connections of a side-by-side read: four for the index, one for the
/// policy check beside it and one witness.
const CONNECTIONS: u32 = 6;

/// What the event log says about each session.
pub(super) struct EventFacts {
    counts: HashMap<String, (i64, i64, i64)>,
    activity: HashMap<String, Option<i64>>,
    markers: HashMap<String, Option<String>>,
    controls: HashMap<String, bool>,
    recoveries: HashMap<String, bool>,
}

/// The same for one session.
pub(super) struct SessionFacts {
    pub(super) event_count: u64,
    pub(super) first_event_seq: Option<u64>,
    pub(super) last_event_seq: Option<u64>,
    pub(super) last_event_at_ms: Option<i64>,
    pub(super) context_marker: Option<String>,
    pub(super) turn_control_evidence: bool,
    pub(super) awaiting_provider_recovery: bool,
}

impl EventFacts {
    /// A live session is in every per-session read of the same state. One that
    /// is not would look like an empty session, so refuse it.
    pub(super) fn take(&mut self, id: &str) -> Result<SessionFacts> {
        let missing = || format!("the restore index reads disagree about session {id}");
        let (event_count, first_event_seq, last_event_seq) =
            self.counts
                .get(id)
                .map_or((0, None, None), |(count, first, last)| {
                    (
                        u64::try_from(*count).unwrap_or(0),
                        u64::try_from(*first).ok(),
                        u64::try_from(*last).ok(),
                    )
                });
        Ok(SessionFacts {
            event_count,
            first_event_seq,
            last_event_seq,
            last_event_at_ms: self.activity.remove(id).with_context(missing)?,
            context_marker: self.markers.remove(id).with_context(missing)?,
            turn_control_evidence: self.controls.remove(id).with_context(missing)?,
            awaiting_provider_recovery: self.recoveries.remove(id).with_context(missing)?,
        })
    }
}

/// One value for each session, from its own bounded index lookup.
fn per_session(value: &str) -> String {
    format!("SELECT sessions.id, {value} FROM sessions WHERE deleted_at_ms IS NULL")
}

async fn session_rows(conn: &mut SqliteConnection) -> Result<Vec<SqliteSessionRow>> {
    sql::query_as(
        "SELECT id, CAST(COALESCE((SELECT agent_no FROM session_agents WHERE session_id=sessions.id AND state='active'),1) AS INTEGER) AS active_agent_no, (SELECT COUNT(*) FROM session_agents WHERE session_id=sessions.id) AS agent_count, created_at_ms, provider, provider_version, provider_generation_digest, \
         provider_account_id, provider_auth_generation, provider_behavior, machine_id, workspace_id, workspace_name, workspace_source_path, \
         execution_binding, cwd, title, origin, status, agent_session_id, \
         system, next_seq, queue, drafts, \
         config_options, config_preferences, mobile_review_state, folder_id, trashed_at_ms, last_usage, \
         COALESCE(owner_user_id, CASE WHEN required_policy_schema=1 THEN 'local' END) AS owner_user_id, \
         (SELECT username FROM users WHERE users.id = sessions.owner_user_id) AS owner_username \
         FROM sessions WHERE deleted_at_ms IS NULL \
         ORDER BY position IS NULL, position ASC, created_at_ms ASC",
    )
    .fetch_all(conn)
    .await
    .context("SELECT SQLite sessions")
}

async fn counts(conn: &mut SqliteConnection) -> Result<HashMap<String, (i64, i64, i64)>> {
    let rows: Vec<(String, i64, i64, i64)> = sql::query_as(RESTORE_EVENT_COUNTS)
        .fetch_all(conn)
        .await
        .context("SELECT SQLite restore event counts")?;
    Ok(rows
        .into_iter()
        .map(|(id, count, first, last)| (id, (count, first, last)))
        .collect())
}

async fn activity(conn: &mut SqliteConnection) -> Result<HashMap<String, Option<i64>>> {
    let sql = per_session(&format!(
        "(SELECT ts_ms FROM events INDEXED BY events_session_activity_idx \
          WHERE session_id = sessions.id AND {} \
          ORDER BY seq DESC LIMIT 1)",
        activity_predicate(),
    ));
    let rows: Vec<(String, Option<i64>)> = sql::query_as(&sql)
        .fetch_all(conn)
        .await
        .context("SELECT SQLite session activity")?;
    Ok(rows.into_iter().collect())
}

async fn markers(conn: &mut SqliteConnection) -> Result<HashMap<String, Option<String>>> {
    let sql = per_session(&format!(
        "(SELECT CASE WHEN json_extract(payload, '$.update.sessionUpdate') = '{switch_marker}' AND json_extract(payload, '$.update.resumesNative') = 1 THEN 'user_message_chunk' ELSE json_extract(payload, '$.update.sessionUpdate') END FROM events INDEXED BY events_session_context_marker_v2_idx \
          WHERE session_id = sessions.id AND json_extract(payload, '$.kind') = 'update' \
             AND json_extract(payload, '$.update.sessionUpdate') IN ('user_message_chunk','{fork_origin}',{boundaries}) \
          ORDER BY seq DESC LIMIT 1)",
        fork_origin = crate::store::restore::FORK_ORIGIN,
        boundaries = crate::context_rollover::boundary_updates_sql(),
        switch_marker = crate::context_rollover::AGENT_SWITCH_UPDATE,
    ));
    let rows: Vec<(String, Option<String>)> = sql::query_as(&sql)
        .fetch_all(conn)
        .await
        .context("SELECT SQLite context markers")?;
    Ok(rows.into_iter().collect())
}

async fn controls(conn: &mut SqliteConnection) -> Result<HashMap<String, bool>> {
    let sql = per_session(
        "EXISTS(SELECT 1 FROM events INDEXED BY events_session_turn_control_idx WHERE session_id = sessions.id AND ( \
           json_extract(payload, '$.kind') IS NULL \
           OR (json_extract(payload, '$.kind') = 'lifecycle' AND NOT COALESCE(json_extract(payload, '$.status') IN ('starting','running','exited','crashed'), FALSE)) \
           OR (json_extract(payload, '$.kind') = 'update' AND json_extract(payload, '$.update.sessionUpdate') IS NULL)))",
    );
    let rows: Vec<(String, bool)> = sql::query_as(&sql)
        .fetch_all(conn)
        .await
        .context("SELECT SQLite turn control evidence")?;
    Ok(rows.into_iter().collect())
}

async fn recoveries(conn: &mut SqliteConnection) -> Result<HashMap<String, bool>> {
    let sql = per_session(
        "COALESCE((SELECT COALESCE(instr(json_extract(payload, '$.detail'), 'Provider authentication required - ') > 0, FALSE) \
          FROM events INDEXED BY events_session_auth_recovery_idx WHERE session_id = sessions.id AND (json_extract(payload, '$.kind') = 'turn_end' \
            OR (json_extract(payload, '$.kind') = 'lifecycle' AND json_extract(payload, '$.status') = 'crashed' AND json_extract(payload, '$.detail') IS NOT NULL)) \
          ORDER BY seq DESC LIMIT 1), FALSE)",
    );
    let rows: Vec<(String, bool)> = sql::query_as(&sql)
        .fetch_all(conn)
        .await
        .context("SELECT SQLite authentication recovery")?;
    Ok(rows.into_iter().collect())
}

async fn data_version(conn: &mut SqliteConnection) -> Result<i64> {
    sql::query_scalar("PRAGMA data_version")
        .fetch_one(conn)
        .await
        .context("reading the SQLite data version")
}

impl SqliteStorage {
    /// The index in one snapshot, on one connection.
    pub(in crate::store) async fn load_restore_index(&self) -> Result<Vec<RestoreIndexRow>> {
        let mut tx = sql::begin(&self.pool)
            .await
            .context("opening the restore index snapshot")?;
        let rows = session_rows(&mut tx).await?;
        let facts = EventFacts {
            counts: counts(&mut tx).await?,
            activity: activity(&mut tx).await?,
            markers: markers(&mut tx).await?,
            controls: controls(&mut tx).await?,
            recoveries: recoveries(&mut tx).await?,
        };
        sql::rollback(tx).await?;
        index_rows(rows, facts)
    }

    /// The same index and `beside`, read side by side. `None` when they may
    /// not have seen one state, or when the pool is too small to leave a
    /// connection for a writer: the caller reads again in sequence.
    pub(in crate::store) async fn load_restore_index_beside<F>(
        &self,
        beside: impl FnOnce(PoolConnection<Sqlite>) -> F,
    ) -> Result<Option<Vec<RestoreIndexRow>>>
    where
        F: Future<Output = Result<()>>,
    {
        if self.pool.options().get_max_connections() <= CONNECTIONS {
            return Ok(None);
        }
        // Open all of them before the witness looks: `auto_vacuum`, which each
        // new connection sets, commits.
        let connect = || sql::acquire(&self.pool);
        let mut witness = connect().await?;
        let mut first = connect().await?;
        let mut second = connect().await?;
        let mut third = connect().await?;
        let mut short = connect().await?;
        let policies = connect().await?;
        let read = unchanged_during(&mut witness, async {
            tokio::try_join!(
                counts(&mut first),
                activity(&mut second),
                markers(&mut third),
                async {
                    // Three short reads share a connection.
                    let rows = session_rows(&mut short).await?;
                    let controls = controls(&mut short).await?;
                    Ok((rows, controls, recoveries(&mut short).await?))
                },
                beside(policies),
            )
        })
        .await?;
        let Some((counts, activity, markers, (rows, controls, recoveries), ())) = read else {
            return Ok(None);
        };
        let facts = EventFacts {
            counts,
            activity,
            markers,
            controls,
            recoveries,
        };
        index_rows(rows, facts).map(Some)
    }
}

/// Run `reads` and return `None` if anything was committed meanwhile. SQLite
/// changes `data_version` on a connection for each commit of another one, so
/// equal values mean that all reads saw one state.
async fn unchanged_during<T>(
    witness: &mut SqliteConnection,
    reads: impl Future<Output = Result<T>>,
) -> Result<Option<T>> {
    let before = data_version(witness).await?;
    let read = reads.await?;
    let unchanged = data_version(witness).await? == before;
    Ok(unchanged.then_some(read))
}

fn index_rows(rows: Vec<SqliteSessionRow>, mut facts: EventFacts) -> Result<Vec<RestoreIndexRow>> {
    let mut index = Vec::with_capacity(rows.len());
    for row in rows {
        let facts = facts.take(&row.id)?;
        index.extend(SqliteStorage::index_row(row, facts));
    }
    Ok(index)
}

#[cfg(test)]
mod tests;
