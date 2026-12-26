use super::worktree_deletions::ISOLATED_WEB;
use crate::store::observed_sql as sql;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context as _, Result};
use chrono::Utc;
use futures::TryStreamExt as _;
use sqlx::{Postgres, Row as _, Transaction};

use super::{
    ArchivedLineageSegment, ChildDisplayLineage, LineageEdge, LineageHistoryOutcome,
    LineageHistoryPage, MAX_MATERIALIZED_HOPS, decode_lineage_events, empty_sealed_page,
    next_segment_id, to_i64_seq,
};
use crate::store::PostgresStorage;
use crate::store::eval_sources::pre_delete::Prepared;

#[derive(sqlx::FromRow)]
struct PgEdgeRow {
    child_session_id: String,
    hop_order: i32,
    parent_session_id: String,
    parent_is_root: bool,
    owner_user_id: String,
    kind: String,
    before_seq: i64,
    source_title: String,
    source_provider: String,
    segment_id: Option<String>,
    display_detached: bool,
    edge_version: i64,
    created_at_ms: i64,
}

impl From<PgEdgeRow> for LineageEdge {
    fn from(row: PgEdgeRow) -> Self {
        Self {
            child_session_id: row.child_session_id,
            hop_order: u32::try_from(row.hop_order).unwrap_or(1),
            parent_session_id: row.parent_session_id,
            parent_is_root: row.parent_is_root,
            owner_user_id: row.owner_user_id,
            kind: row.kind,
            before_seq: u64::try_from(row.before_seq).unwrap_or(0),
            source_title: row.source_title,
            source_provider: row.source_provider,
            segment_id: row.segment_id,
            display_detached: row.display_detached,
            edge_version: u64::try_from(row.edge_version).unwrap_or(1),
            created_at_ms: row.created_at_ms,
        }
    }
}

#[derive(sqlx::FromRow)]
struct PgSegmentRow {
    segment_id: String,
    source_session_id: String,
    owner_user_id: String,
    title: String,
    provider: String,
    before_seq: i64,
    reason: String,
    created_at_ms: i64,
}

impl From<PgSegmentRow> for ArchivedLineageSegment {
    fn from(row: PgSegmentRow) -> Self {
        Self {
            segment_id: row.segment_id,
            source_session_id: row.source_session_id,
            owner_user_id: row.owner_user_id,
            title: row.title,
            provider: row.provider,
            before_seq: u64::try_from(row.before_seq).unwrap_or(0),
            reason: row.reason,
            created_at_ms: row.created_at_ms,
        }
    }
}

const EDGE_SELECT: &str = "\
SELECT child_session_id, hop_order, parent_session_id, parent_is_root, owner_user_id, \
       kind, before_seq, source_title, source_provider, segment_id, display_detached, \
       edge_version, created_at_ms \
FROM session_lineage_edges";

async fn read_history_page_in_tx(
    tx: &mut Transaction<'_, Postgres>,
    edge: &LineageEdge,
    before_seq: u64,
    page_size: usize,
) -> Result<LineageHistoryPage> {
    let effective_before = before_seq.min(edge.before_seq);
    if effective_before == 0 {
        return Ok(empty_sealed_page(
            edge.segment_id.clone(),
            edge.edge_version,
        ));
    }
    let before_i64 = to_i64_seq(effective_before)?;
    let limit = i64::try_from(page_size).context("lineage page size overflow")?;
    if let Some(segment_id) = edge.segment_id.as_deref() {
        let rows: Vec<(i64, serde_json::Value)> = sql::query_as(
            "SELECT seq, payload FROM archived_lineage_events \
             WHERE segment_id = $1 AND seq < $2 ORDER BY seq DESC LIMIT $3",
        )
        .bind(segment_id)
        .bind(before_i64)
        .bind(limit)
        .fetch_all(&mut **tx)
        .await
        .with_context(|| format!("SELECT archived lineage page for {segment_id}"))?;
        let events = decode_lineage_events(&edge.parent_session_id, rows);
        let oldest = events.first().map(|event| event.seq);
        let reached_start = match oldest {
            Some(seq) => !sql::query_scalar::<_, bool>(
                "SELECT EXISTS(SELECT 1 FROM archived_lineage_events \
                 WHERE segment_id = $1 AND seq < $2)",
            )
            .bind(segment_id)
            .bind(to_i64_seq(seq)?)
            .fetch_one(&mut **tx)
            .await
            .context("SELECT archived lineage start")?,
            None => true,
        };
        let next_before_seq = (!reached_start).then_some(oldest.unwrap_or(0));
        return Ok(LineageHistoryPage {
            events,
            next_before_seq,
            reached_start,
            is_sealed: true,
            segment_id: Some(segment_id.to_owned()),
            edge_version: edge.edge_version,
        });
    }
    let rows: Vec<(i64, serde_json::Value)> = sql::query_as(
        "SELECT seq, payload FROM events \
         WHERE session_id = $1 AND seq < $2 ORDER BY seq DESC LIMIT $3",
    )
    .bind(&edge.parent_session_id)
    .bind(before_i64)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
    .with_context(|| format!("SELECT live lineage page for {}", edge.parent_session_id))?;
    let events = decode_lineage_events(&edge.parent_session_id, rows);
    let oldest = events.first().map(|event| event.seq);
    let reached_start = match oldest {
        Some(seq) => !sql::query_scalar::<_, bool>(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = $1 AND seq < $2)",
        )
        .bind(&edge.parent_session_id)
        .bind(to_i64_seq(seq)?)
        .fetch_one(&mut **tx)
        .await
        .context("SELECT live lineage start")?,
        None => true,
    };
    let session_next_seq: Option<i64> =
        sql::query_scalar("SELECT next_seq FROM sessions WHERE id = $1")
            .bind(&edge.parent_session_id)
            .fetch_optional(&mut **tx)
            .await
            .context("SELECT parent next_seq for lineage seal")?;
    let is_sealed = session_next_seq
        .and_then(|value| u64::try_from(value).ok())
        .is_some_and(|next_seq| next_seq >= edge.before_seq);
    let next_before_seq = (!reached_start).then_some(oldest.unwrap_or(effective_before));
    Ok(LineageHistoryPage {
        events,
        next_before_seq,
        reached_start,
        is_sealed,
        segment_id: None,
        edge_version: edge.edge_version,
    })
}

/// Seal any live unsealed child prefixes referencing `session_id` BEFORE Clear
/// deletes its `events`, and detach ONLY `session_id`'s own display edges while
/// preserving existing descendants' materialized ancestor hops and `hop_order = 1`
/// auth ancestry.
pub(in crate::store) async fn seal_lineage_on_clear_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
) -> Result<()> {
    let now_ms = Utc::now().timestamp_millis();
    sql::query("SELECT id FROM sessions WHERE id = $1 FOR UPDATE")
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await
        .with_context(|| format!("lock PG session row for lineage clear {session_id}"))?;
    sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = $1 AND hop_order > 1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("drop deeper display hops on clear for {session_id}"))?;

    sql::query(
        "UPDATE session_lineage_edges \
         SET display_detached = TRUE, segment_id = NULL, edge_version = edge_version + 1 \
         WHERE child_session_id = $1 AND hop_order = 1 \
           AND (NOT display_detached OR segment_id IS NOT NULL)",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("detach lineage display edge on clear for {session_id}"))?;

    sql::query("DELETE FROM session_turn_completions WHERE session_id = $1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("clear turn completions for {session_id}"))?;

    sql::query(
        "UPDATE session_duplicate_receipts \
         SET state = 'cleared', updated_at_ms = $2 \
         WHERE source_session_id = $1 \
           AND state = 'reserved' \
           AND before_seq > 0 \
           AND NOT EXISTS ( \
             SELECT 1 FROM session_lineage_edges e \
             WHERE e.child_session_id = session_duplicate_receipts.destination_session_id \
           )",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| {
        format!("invalidate un-edged reserved duplicates on clear for {session_id}")
    })?;

    let max_before: Option<i64> = sql::query_scalar(
        "SELECT MAX(before_seq) FROM session_lineage_edges \
         WHERE parent_session_id = $1 AND segment_id IS NULL AND NOT display_detached \
           AND child_session_id IN (SELECT id FROM sessions)",
    )
    .bind(session_id)
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("check child lineage prefixes for {session_id}"))?;
    if let Some(max_before) = max_before {
        seal_session_prefix_pg(tx, session_id, max_before, "clear", now_ms).await?;
    }
    gc_unreferenced_segments_pg(tx).await
}

/// Seal referenced child prefixes and mark duplicate receipts terminal when a
/// session is logically deleted from Trash (eliminating any gap during the
/// 3-day purge grace window).
pub(in crate::store) async fn seal_lineage_on_delete_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
) -> Result<()> {
    let now_ms = Utc::now().timestamp_millis();
    sql::query(
        "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = $2 \
         WHERE destination_session_id = $1 AND state <> 'deleted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("mark deleted duplicate receipt for {session_id}"))?;

    let max_before: Option<i64> = sql::query_scalar(
        "SELECT MAX(before_seq) FROM session_lineage_edges \
         WHERE parent_session_id = $1 AND segment_id IS NULL AND NOT display_detached \
           AND child_session_id IN (SELECT id FROM sessions WHERE id <> $1)",
    )
    .bind(session_id)
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("check child lineage prefixes on delete for {session_id}"))?;
    if let Some(max_before) = max_before {
        seal_session_prefix_pg(tx, session_id, max_before, "delete", now_ms).await?;
    }
    Ok(())
}

async fn seal_session_prefix_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
    max_before: i64,
    reason: &str,
    now_ms: i64,
) -> Result<()> {
    let meta: Option<(String, String, String)> = sql::query_as(
        "SELECT COALESCE(owner_user_id, ''), title, provider FROM sessions WHERE id = $1",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .with_context(|| format!("read session metadata for lineage archive {session_id}"))?;
    let Some((owner_user_id, title, provider)) = meta else {
        return Ok(());
    };
    let segment_id = next_segment_id(session_id, now_ms, reason);
    sql::query(
        "INSERT INTO archived_lineage_segments \
         (segment_id, source_session_id, owner_user_id, title, provider, before_seq, reason, created_at_ms) \
         VALUES ($1, $2, $3, $4, $5, $6, $7, $8)",
    )
    .bind(&segment_id)
    .bind(session_id)
    .bind(&owner_user_id)
    .bind(&title)
    .bind(&provider)
    .bind(max_before)
    .bind(reason)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("INSERT archived_lineage_segments {segment_id}"))?;

    if max_before > 0 {
        sql::query(
            "INSERT INTO archived_lineage_events (segment_id, seq, ts_ms, payload) \
             SELECT $1, seq, (extract(epoch FROM ts) * 1000)::bigint, payload \
             FROM events WHERE session_id = $2 AND seq < $3",
        )
        .bind(&segment_id)
        .bind(session_id)
        .bind(max_before)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("copy events into archived_lineage_events {segment_id}"))?;
    }

    sql::query(
        "UPDATE session_lineage_edges \
         SET segment_id = $1, edge_version = edge_version + 1 \
         WHERE parent_session_id = $2 AND segment_id IS NULL AND NOT display_detached \
           AND before_seq <= $3",
    )
    .bind(&segment_id)
    .bind(session_id)
    .bind(max_before)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("attach archived segment {segment_id} to lineage edges"))?;
    Ok(())
}

async fn gc_unreferenced_segments_pg(tx: &mut Transaction<'_, Postgres>) -> Result<()> {
    sql::query(
        "DELETE FROM archived_lineage_segments \
         WHERE segment_id NOT IN ( \
           SELECT segment_id FROM session_lineage_edges WHERE segment_id IS NOT NULL \
         )",
    )
    .execute(&mut **tx)
    .await
    .context("GC unreferenced archived lineage segments")?;
    Ok(())
}

/// Canonical lock order: every expired candidate session row in ascending
/// id order first, then the approvals they own, then the `session_work`
/// recheck that yields the purge set.
async fn lock_purge_candidates_pg<'a>(
    store: &crate::store::Store,
    storage: &'a PostgresStorage,
    days: i32,
    guards: &str,
    now_ms: i64,
) -> Result<(
    Transaction<'a, Postgres>,
    Vec<String>,
    HashMap<String, Prepared>,
)> {
    let select_sql = format!(
        "SELECT id FROM sessions WHERE deleted_at IS NOT NULL \
         AND COALESCE(purge_after_at, deleted_at + make_interval(days => $1::int)) < now() \
         {} ORDER BY id COLLATE \"C\" FOR UPDATE",
        crate::store::session_work::NO_PENDING_PLUGIN_UNINSTALL
    );
    let (mut tx, candidates, prepared) =
        Box::pin(crate::store::eval_sources::pre_delete::begin_purge_pg(
            store,
            &storage.pool,
            &select_sql,
            days,
        ))
        .await?;
    crate::store::managed_calls::expire_approvals_for_locked_pg(&mut tx, &candidates, now_ms)
        .await?;
    let purging = if candidates.is_empty() {
        Vec::new()
    } else {
        sql::query_scalar(&format!(
            "SELECT id FROM sessions WHERE id = ANY($1::text[]) {guards} ORDER BY id"
        ))
        .bind(&candidates)
        .fetch_all(&mut *tx)
        .await
        .context("recheck purge candidates against session_work")?
    };
    Ok((tx, purging, prepared))
}

/// Purge expired soft-deleted sessions while archiving referenced lineage
/// prefixes for surviving descendants, revalidating retention protection at
/// deletion time, and separating display GC from auth-only edge retention.
pub(in crate::store) async fn purge_deleted_pg(
    store: &crate::store::Store,
    storage: &PostgresStorage,
    retention_days: i64,
) -> Result<u64> {
    let now_ms = Utc::now().timestamp_millis();
    let days = i32::try_from(retention_days).unwrap_or(3);
    let guards = crate::store::session_work::work_purge_guards(
        &crate::store::session_work::MovedWork::default(),
    );
    let (mut tx, purging, prepared) =
        lock_purge_candidates_pg(store, storage, days, &guards, now_ms).await?;

    let to_archive: Vec<(String, i64)> = if purging.is_empty() {
        Vec::new()
    } else {
        sql::query_as(
            "SELECT e.parent_session_id, MAX(e.before_seq) \
             FROM session_lineage_edges AS e \
             WHERE e.parent_session_id = ANY($1::text[]) \
               AND e.segment_id IS NULL \
               AND NOT e.display_detached \
               AND e.child_session_id IN ( \
                 SELECT id FROM sessions WHERE NOT (id = ANY($1::text[])) \
               ) \
             GROUP BY e.parent_session_id",
        )
        .bind(&purging)
        .fetch_all(&mut *tx)
        .await
        .context("compute display-reachable lineage ancestors before purge")?
    };

    for (session_id, max_before) in to_archive {
        seal_session_prefix_pg(&mut tx, &session_id, max_before, "purge", now_ms).await?;
    }
    let mut native_scopes = std::collections::HashMap::new();
    for session_id in &purging {
        crate::store::turn_cache_facts::project_missing_for_session_pg(&mut tx, session_id).await?;
        let scopes =
            crate::store::native_conversation_purges::writers::collect_purging_session_scope_pg(
                &mut tx,
                session_id,
                prepared.get(session_id).and_then(Prepared::children),
            )
            .await?;
        native_scopes.insert(session_id.clone(), scopes);
    }

    let actually_purged: Vec<(String, Option<String>)> = if purging.is_empty() {
        Vec::new()
    } else {
        let delete_sql = format!(
            "DELETE FROM sessions WHERE id = ANY($1::text[]) \
             AND deleted_at IS NOT NULL \
             AND COALESCE(purge_after_at, deleted_at + make_interval(days => $2::int)) < now() \
             {guards} RETURNING id, owner_user_id, machine_id, execution_binding::text, {ISOLATED_WEB}"
        );
        let rows = sql::query_as(&delete_sql)
            .bind(&purging)
            .bind(days)
            .fetch_all(&mut *tx)
            .await
            .context("purge soft-deleted sessions")?;
        super::worktree_deletions::archive_pg(&mut tx, rows).await?
    };
    crate::store::session_pinned_docs::purge_session_pins_pg(&mut tx, &actually_purged, now_ms)
        .await?;
    for (session_id, _) in &actually_purged {
        for scope in native_scopes.get(session_id).into_iter().flatten() {
            crate::store::native_conversation_purges::writers::enqueue_purged_session_scope_pg(
                &mut tx, scope, now_ms,
            )
            .await?;
        }
    }
    let purged_count = u64::try_from(actually_purged.len()).unwrap_or(0);

    if !actually_purged.is_empty() {
        let purged_ids = actually_purged
            .iter()
            .map(|(id, _)| id.clone())
            .collect::<Vec<_>>();
        // Same snapshot as the session DELETE: exactly the purged set.
        sql::query("DELETE FROM prompt_dispatches WHERE session_id = ANY($1::text[])")
            .bind(&purged_ids)
            .execute(&mut *tx)
            .await
            .context("purge prompt_dispatches of purged sessions")?;
        sql::query(
            "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = $2 \
             WHERE destination_session_id = ANY($1::text[]) AND state <> 'deleted'",
        )
        .bind(purged_ids)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .context("mark purged duplicate receipts deleted")?;
    }

    // Separate display reachability from auth reachability: auth-only edges
    // keep parent IDs without pinning archived transcript segments/artifacts.
    gc_lineage_edges_pg(&mut tx).await?;
    sql::commit(tx).await?;
    prune_pg_artifacts(storage).await?;
    Ok(purged_count)
}

async fn gc_lineage_edges_pg(tx: &mut sqlx::Transaction<'_, sqlx::Postgres>) -> Result<()> {
    sql::query(
        "UPDATE session_lineage_edges \
         SET segment_id = NULL, \
             display_detached = CASE WHEN child_session_id NOT IN (SELECT id FROM sessions) THEN TRUE ELSE display_detached END, \
             edge_version = edge_version + 1 \
         WHERE (segment_id IS NOT NULL AND (display_detached OR child_session_id NOT IN (SELECT id FROM sessions))) \
            OR (NOT display_detached AND child_session_id NOT IN (SELECT id FROM sessions))",
    )
    .execute(&mut **tx)
    .await
    .context("detach segments from non-display-reachable lineage edges")?;

    sql::query(
        "DELETE FROM session_lineage_edges \
         WHERE hop_order > 1 \
           AND (display_detached OR child_session_id NOT IN (SELECT id FROM sessions))",
    )
    .execute(&mut **tx)
    .await
    .context("GC unreachable deeper lineage display edges")?;

    sql::query(
        "WITH RECURSIVE auth_reachable(id) AS ( \
           SELECT id FROM sessions \
           UNION \
           SELECT e.parent_session_id FROM session_lineage_edges AS e \
           JOIN auth_reachable AS r ON e.child_session_id = r.id \
           WHERE e.hop_order = 1 \
         ) \
         DELETE FROM session_lineage_edges \
         WHERE hop_order = 1 AND child_session_id NOT IN (SELECT id FROM auth_reachable)",
    )
    .execute(&mut **tx)
    .await
    .context("GC unreachable auth lineage edges")?;

    gc_unreferenced_segments_pg(tx).await?;
    Ok(())
}

async fn prune_pg_artifacts(storage: &PostgresStorage) -> Result<()> {
    let mut referenced = HashSet::new();
    let mut rows = sql::query(
        "SELECT DISTINCT value #>> ARRAY[]::text[] AS reference \
         FROM events \
         CROSS JOIN LATERAL jsonb_path_query( \
             payload, \
             'strict $.** ? (@.type() == \"string\" && @ starts with \"/api/artifacts/\")'::jsonpath \
         ) AS value \
         UNION SELECT DISTINCT value #>> ARRAY[]::text[] AS reference \
         FROM archived_lineage_events \
         CROSS JOIN LATERAL jsonb_path_query( \
             payload, \
             'strict $.** ? (@.type() == \"string\" && @ starts with \"/api/artifacts/\")'::jsonpath \
         ) AS value \
         UNION SELECT value #>> ARRAY[]::text[] AS reference \
         FROM managed_agent_calls \
         CROSS JOIN LATERAL jsonb_path_query(document::jsonb, 'lax $.result.artifacts[*].url') AS value \
         WHERE jsonb_typeof(value) = 'string'",
    )
    .fetch(&storage.pool);
    while let Some(row) = rows
        .try_next()
        .await
        .context("scan retained PostgreSQL artifact references")?
    {
        let reference: String = row.try_get("reference")?;
        crate::artifacts::collect_references(
            &serde_json::Value::String(reference),
            &mut referenced,
        );
    }
    drop(rows);
    // Live widget documents are TEXT that PostgreSQL's JSON types may refuse
    // (an escaped NUL in opaque app props is valid JSON): they are parsed
    // here, so no stored widget can fail the sweep.
    crate::store::session_widgets::collect_live_widget_references_pg(
        &storage.pool,
        &mut referenced,
    )
    .await
    .context("scan live widget artifact references")?;
    // Versions of cleared widgets (a predecessor's Clear leaves them) are
    // deleted with their bytes; HTML versions hold no artifacts.
    let artifacts_removed = storage
        .artifacts
        .prune_unreferenced(&referenced, Duration::from_hours(24))
        .context("prune unreferenced PostgreSQL event artifacts")?;
    if artifacts_removed > 0 {
        tracing::info!(artifacts_removed, "purged unreferenced event artifacts");
    }
    Ok(())
}

#[cfg(test)]
async fn purge_waits_for_uninstall_of_any_agent_provider_contract(url: &str) {
    let dir = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect(url, dir.path().join("artifacts"))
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
    store.delete_session("guarded").await.unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 0);
    store
        .execute_for_test(
            "UPDATE plugin_uninstall_operations SET phase='completed' WHERE operation_id='op'",
        )
        .await
        .unwrap();
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
}

#[cfg(test)]
#[tokio::test]
async fn purge_waits_for_uninstall_of_any_agent_provider() {
    purge_waits_for_uninstall_of_any_agent_provider_contract("sqlite::memory:").await;
}
