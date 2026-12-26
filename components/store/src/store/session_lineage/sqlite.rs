use super::moved_purge::Rest;
use super::worktree_deletions::ISOLATED_WEB;
use crate::store::observed_sql as sql;
use std::collections::{HashMap, HashSet};
use std::time::Duration;

use anyhow::{Context as _, Result, ensure};
use chrono::Utc;
use futures::TryStreamExt as _;
use sqlx::{Row as _, Sqlite, Transaction};

use super::{
    ArchivedLineageSegment, ChildDisplayLineage, LineageEdge, LineageHistoryOutcome,
    LineageHistoryPage, MAX_MATERIALIZED_HOPS, decode_lineage_events, empty_sealed_page,
    next_segment_id, to_i64_seq,
};
use crate::store::Store;
use crate::store::eval_sources::pre_delete::Prepared;
use crate::store::native_conversation_purges::PurgedSessionNativeScope;
use crate::store::sqlite::SqliteStorage;
use crate::store::transcripts::Within;

#[derive(sqlx::FromRow)]
struct SqliteEdgeRow {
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

impl From<SqliteEdgeRow> for LineageEdge {
    fn from(row: SqliteEdgeRow) -> Self {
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
struct SqliteSegmentRow {
    segment_id: String,
    source_session_id: String,
    owner_user_id: String,
    title: String,
    provider: String,
    before_seq: i64,
    reason: String,
    created_at_ms: i64,
}

impl From<SqliteSegmentRow> for ArchivedLineageSegment {
    fn from(row: SqliteSegmentRow) -> Self {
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

fn decode_json_rows(raw: Vec<(i64, String)>) -> Vec<(i64, serde_json::Value)> {
    raw.into_iter()
        .filter_map(
            |(seq, text)| match serde_json::from_str::<serde_json::Value>(&text) {
                Ok(value) => Some((seq, value)),
                Err(error) => {
                    tracing::warn!(%error, seq, "skipping malformed SQLite lineage event JSON");
                    None
                }
            },
        )
        .collect()
}

impl SqliteStorage {
    pub(super) async fn upsert_lineage_edge(&self, edge: &LineageEdge) -> Result<()> {
        let mut tx = sql::immediate(&self.pool, "session_lineage::upsert_lineage_edge").await?;
        let hop_order = i32::try_from(edge.hop_order.max(1)).unwrap_or(1);
        sql::query(
            "INSERT INTO session_lineage_edges ( \
               child_session_id, hop_order, parent_session_id, parent_is_root, owner_user_id, \
               kind, before_seq, source_title, source_provider, segment_id, display_detached, \
               edge_version, created_at_ms \
             ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, ?11, ?12, ?13) \
             ON CONFLICT (child_session_id, hop_order) DO UPDATE SET \
               parent_session_id = excluded.parent_session_id, \
               parent_is_root = excluded.parent_is_root, \
               owner_user_id = excluded.owner_user_id, \
               kind = excluded.kind, \
               before_seq = excluded.before_seq, \
               source_title = excluded.source_title, \
               source_provider = excluded.source_provider, \
               segment_id = excluded.segment_id, \
               display_detached = excluded.display_detached, \
               edge_version = session_lineage_edges.edge_version + 1",
        )
        .bind(&edge.child_session_id)
        .bind(hop_order)
        .bind(&edge.parent_session_id)
        .bind(edge.parent_is_root)
        .bind(&edge.owner_user_id)
        .bind(&edge.kind)
        .bind(to_i64_seq(edge.before_seq)?)
        .bind(&edge.source_title)
        .bind(&edge.source_provider)
        .bind(edge.segment_id.as_deref())
        .bind(edge.display_detached)
        .bind(to_i64_seq(edge.edge_version.max(1))?)
        .bind(edge.created_at_ms)
        .execute(&mut *tx)
        .await
        .with_context(|| format!("UPSERT SQLite lineage edge for {}", edge.child_session_id))?;

        if hop_order == 1 {
            sql::query(
                "DELETE FROM session_lineage_edges WHERE child_session_id = ?1 AND hop_order > 1",
            )
            .bind(&edge.child_session_id)
            .execute(&mut *tx)
            .await
            .context("clear prior SQLite materialized lineage hops")?;

            if !edge.display_detached {
                let parent_hops: Vec<SqliteEdgeRow> = sql::query_as(&format!(
                    "{EDGE_SELECT} WHERE child_session_id = ?1 AND NOT display_detached \
                     ORDER BY hop_order ASC LIMIT ?2"
                ))
                .bind(&edge.parent_session_id)
                .bind(i64::from(MAX_MATERIALIZED_HOPS.saturating_sub(1)))
                .fetch_all(&mut *tx)
                .await
                .context("read SQLite parent display hops for materialization")?;
                let mut seen = HashSet::from([
                    edge.child_session_id.clone(),
                    edge.parent_session_id.clone(),
                ]);
                for (next_hop, inherited) in (2_i32..).zip(parent_hops) {
                    if !seen.insert(inherited.parent_session_id.clone()) {
                        break;
                    }
                    sql::query(
                        "INSERT INTO session_lineage_edges ( \
                           child_session_id, hop_order, parent_session_id, parent_is_root, \
                           owner_user_id, kind, before_seq, source_title, source_provider, \
                           segment_id, display_detached, edge_version, created_at_ms \
                         ) VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8, ?9, ?10, 0, 1, ?11)",
                    )
                    .bind(&edge.child_session_id)
                    .bind(next_hop)
                    .bind(&inherited.parent_session_id)
                    .bind(inherited.parent_is_root)
                    .bind(&edge.owner_user_id)
                    .bind(&inherited.kind)
                    .bind(inherited.before_seq)
                    .bind(&inherited.source_title)
                    .bind(&inherited.source_provider)
                    .bind(inherited.segment_id.as_deref())
                    .bind(inherited.created_at_ms)
                    .execute(&mut *tx)
                    .await
                    .context("materialize SQLite inherited lineage hop")?;
                }
            }
        }
        sql::commit(tx).await?;
        Ok(())
    }

    pub(super) async fn delete_lineage_edge(&self, child_session_id: &str) -> Result<bool> {
        let done = sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = ?1")
            .bind(child_session_id)
            .execute(&self.pool)
            .await
            .with_context(|| format!("DELETE SQLite lineage edge for {child_session_id}"))?;
        Ok(done.rows_affected() > 0)
    }

    pub(super) async fn lineage_edge(&self, child_session_id: &str) -> Result<Option<LineageEdge>> {
        let row = sql::query_as::<_, SqliteEdgeRow>(&format!(
            "{EDGE_SELECT} WHERE child_session_id = ?1 AND hop_order = 1"
        ))
        .bind(child_session_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite lineage edge for {child_session_id}"))?;
        Ok(row.map(LineageEdge::from))
    }

    pub(super) async fn child_display_lineage(
        &self,
        child_session_id: &str,
    ) -> Result<ChildDisplayLineage> {
        let rows = sql::query_as::<_, SqliteEdgeRow>(&format!(
            "{EDGE_SELECT} WHERE child_session_id = ?1 ORDER BY hop_order ASC"
        ))
        .bind(child_session_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite child display lineage for {child_session_id}"))?;
        let has_durable_edge = !rows.is_empty();
        let hops = rows
            .into_iter()
            .map(LineageEdge::from)
            .filter(|edge| !edge.display_detached)
            .collect();
        Ok(ChildDisplayLineage {
            has_durable_edge,
            hops,
        })
    }

    pub(super) async fn load_all_lineage_edges(&self) -> Result<Vec<LineageEdge>> {
        let rows = sql::query_as::<_, SqliteEdgeRow>(&format!(
            "{EDGE_SELECT} ORDER BY child_session_id, hop_order ASC"
        ))
        .fetch_all(&self.pool)
        .await
        .context("SELECT all SQLite lineage edges")?;
        Ok(rows.into_iter().map(LineageEdge::from).collect())
    }

    pub(super) async fn lineage_children(
        &self,
        parent_session_id: &str,
    ) -> Result<Vec<LineageEdge>> {
        let rows = sql::query_as::<_, SqliteEdgeRow>(&format!(
            "{EDGE_SELECT} WHERE parent_session_id = ?1 AND hop_order = 1 ORDER BY created_at_ms DESC"
        ))
        .bind(parent_session_id)
        .fetch_all(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite lineage children for {parent_session_id}"))?;
        Ok(rows.into_iter().map(LineageEdge::from).collect())
    }

    pub(super) async fn lineage_segment(
        &self,
        segment_id: &str,
    ) -> Result<Option<ArchivedLineageSegment>> {
        let row = sql::query_as::<_, SqliteSegmentRow>(
            "SELECT segment_id, source_session_id, owner_user_id, title, provider, \
                    before_seq, reason, created_at_ms \
             FROM archived_lineage_segments WHERE segment_id = ?1",
        )
        .bind(segment_id)
        .fetch_optional(&self.pool)
        .await
        .with_context(|| format!("SELECT SQLite archived lineage segment {segment_id}"))?;
        Ok(row.map(ArchivedLineageSegment::from))
    }

    pub(super) async fn session_has_live_events_before(
        &self,
        session_id: &str,
        before_seq: u64,
    ) -> Result<bool> {
        if before_seq == 0 {
            return Ok(false);
        }
        let exists: i64 = sql::query_scalar(
            "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = ?1 AND seq < ?2)",
        )
        .bind(session_id)
        .bind(to_i64_seq(before_seq)?)
        .fetch_one(&self.pool)
        .await
        .with_context(|| format!("check SQLite live events for {session_id}"))?;
        Ok(exists != 0)
    }

    pub(super) async fn lineage_history_page(
        &self,
        edge: &LineageEdge,
        before_seq: u64,
        page_size: usize,
    ) -> Result<LineageHistoryPage> {
        let mut tx = sql::begin(&self.pool).await?;
        let page = read_history_page_in_tx(&mut tx, edge, before_seq, page_size).await?;
        sql::commit(tx).await?;
        Ok(page)
    }

    pub(super) async fn lineage_history_page_checked(
        &self,
        child_session_id: &str,
        hop_parent_id: &str,
        owner_user_id: Option<&str>,
        expected_edge_version: Option<u64>,
        before_seq: u64,
        page_size: usize,
    ) -> Result<LineageHistoryOutcome> {
        let mut tx = sql::begin(&self.pool).await?;
        let found = display_edge_in_tx(
            &mut tx,
            child_session_id,
            hop_parent_id,
            owner_user_id,
            expected_edge_version,
        );
        let edge = match found.await? {
            Ok(edge) => edge,
            Err(outcome) => return Ok(outcome),
        };
        let page = read_history_page_in_tx(&mut tx, &edge, before_seq, page_size).await?;
        sql::commit(tx).await?;
        Ok(LineageHistoryOutcome::Page(page))
    }

    /// The edge that shows `hop_parent_id` in the child, or why it does not.
    pub(super) async fn display_edge(
        &self,
        child_session_id: &str,
        hop_parent_id: &str,
        owner_user_id: Option<&str>,
        expected_edge_version: Option<u64>,
    ) -> Result<Result<LineageEdge, LineageHistoryOutcome>> {
        let mut tx = sql::begin(&self.pool).await?;
        display_edge_in_tx(
            &mut tx,
            child_session_id,
            hop_parent_id,
            owner_user_id,
            expected_edge_version,
        )
        .await
    }
}

async fn display_edge_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    child_session_id: &str,
    hop_parent_id: &str,
    owner_user_id: Option<&str>,
    expected_edge_version: Option<u64>,
) -> Result<Result<LineageEdge, LineageHistoryOutcome>> {
    let row = sql::query_as::<_, SqliteEdgeRow>(&format!(
        "{EDGE_SELECT} WHERE child_session_id = ?1 AND parent_session_id = ?2 \
             AND NOT display_detached ORDER BY hop_order ASC LIMIT 1"
    ))
    .bind(child_session_id)
    .bind(hop_parent_id)
    .fetch_optional(&mut **tx)
    .await
    .context("SELECT SQLite snapshot lineage edge")?;
    let Some(edge) = row.map(LineageEdge::from) else {
        return Ok(Err(LineageHistoryOutcome::NotFound));
    };
    if let Some(owner) = owner_user_id
        && edge.owner_user_id != owner
    {
        return Ok(Err(LineageHistoryOutcome::NotFound));
    }
    if let Some(expected) = expected_edge_version
        && expected != edge.edge_version
    {
        return Ok(Err(LineageHistoryOutcome::VersionConflict {
            current_version: edge.edge_version,
        }));
    }
    Ok(Ok(edge))
}

/// A page of rows that were copied to the archive.
async fn read_sealed_page_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
    edge: &LineageEdge,
    segment_id: &str,
    before_i64: i64,
    limit: i64,
) -> Result<LineageHistoryPage> {
    let raw: Vec<(i64, String)> = sql::query_as(
        "SELECT seq, payload FROM archived_lineage_events \
         WHERE segment_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
    )
    .bind(segment_id)
    .bind(before_i64)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
    .with_context(|| format!("SELECT SQLite archived lineage page for {segment_id}"))?;
    let events = decode_lineage_events(&edge.parent_session_id, decode_json_rows(raw));
    let oldest = events.first().map(|event| event.seq);
    let reached_start = match oldest {
        Some(seq) => {
            let exists: i64 = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM archived_lineage_events \
                 WHERE segment_id = ?1 AND seq < ?2)",
            )
            .bind(segment_id)
            .bind(to_i64_seq(seq)?)
            .fetch_one(&mut **tx)
            .await
            .context("SELECT SQLite archived lineage start")?;
            exists == 0
        }
        None => true,
    };
    let next_before_seq = (!reached_start).then_some(oldest.unwrap_or(0));
    Ok(LineageHistoryPage {
        events,
        next_before_seq,
        reached_start,
        is_sealed: true,
        segment_id: Some(segment_id.to_owned()),
        edge_version: edge.edge_version,
    })
}

async fn read_history_page_in_tx(
    tx: &mut Transaction<'_, Sqlite>,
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
        return read_sealed_page_in_tx(tx, edge, segment_id, before_i64, limit).await;
    }
    // Its old rows would be wrong. The caller asks the ledger first, so this is a
    // change in between.
    let kept = Store::transcript_in(&mut **tx, &edge.parent_session_id).await?;
    ensure!(
        matches!(kept, Within::Here(_)),
        "transcript_unavailable: the rows of {} are in the ledger",
        edge.parent_session_id
    );
    let raw: Vec<(i64, String)> = sql::query_as(
        "SELECT seq, payload FROM events \
         WHERE session_id = ?1 AND seq < ?2 ORDER BY seq DESC LIMIT ?3",
    )
    .bind(&edge.parent_session_id)
    .bind(before_i64)
    .bind(limit)
    .fetch_all(&mut **tx)
    .await
    .with_context(|| {
        format!(
            "SELECT SQLite live lineage page for {}",
            edge.parent_session_id
        )
    })?;
    let events = decode_lineage_events(&edge.parent_session_id, decode_json_rows(raw));
    let oldest = events.first().map(|event| event.seq);
    let reached_start = match oldest {
        Some(seq) => {
            let exists: i64 = sql::query_scalar(
                "SELECT EXISTS(SELECT 1 FROM events WHERE session_id = ?1 AND seq < ?2)",
            )
            .bind(&edge.parent_session_id)
            .bind(to_i64_seq(seq)?)
            .fetch_one(&mut **tx)
            .await
            .context("SELECT SQLite live lineage start")?;
            exists == 0
        }
        None => true,
    };
    let session_next_seq: Option<i64> =
        sql::query_scalar("SELECT next_seq FROM sessions WHERE id = ?1")
            .bind(&edge.parent_session_id)
            .fetch_optional(&mut **tx)
            .await
            .context("SELECT SQLite parent next_seq for lineage seal")?;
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

/// See `seal_lineage_on_clear_pg`.
pub(in crate::store) async fn seal_lineage_on_clear_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query("DELETE FROM session_lineage_edges WHERE child_session_id = ?1 AND hop_order > 1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("drop SQLite deeper display hops on clear for {session_id}"))?;

    sql::query(
        "UPDATE session_lineage_edges \
         SET display_detached = 1, segment_id = NULL, edge_version = edge_version + 1 \
         WHERE child_session_id = ?1 AND hop_order = 1 \
           AND (NOT display_detached OR segment_id IS NOT NULL)",
    )
    .bind(session_id)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("detach SQLite lineage display edge on clear for {session_id}"))?;

    sql::query("DELETE FROM session_turn_completions WHERE session_id = ?1")
        .bind(session_id)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("clear SQLite turn completions for {session_id}"))?;

    sql::query(
        "UPDATE session_duplicate_receipts \
         SET state = 'cleared', updated_at_ms = ?2 \
         WHERE source_session_id = ?1 \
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
        format!("invalidate SQLite un-edged reserved duplicates on clear for {session_id}")
    })?;

    let max_before: Option<i64> = sql::query_scalar(
        "SELECT MAX(before_seq) FROM session_lineage_edges \
         WHERE parent_session_id = ?1 AND segment_id IS NULL AND NOT display_detached \
           AND child_session_id IN (SELECT id FROM sessions)",
    )
    .bind(session_id)
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("check SQLite child lineage prefixes for {session_id}"))?;
    if let Some(max_before) = max_before {
        seal_session_prefix_sqlite(tx, session_id, max_before, "clear", now_ms).await?;
    }
    gc_unreferenced_segments_sqlite(tx).await
}

/// See `seal_lineage_on_delete_pg`.
pub(in crate::store) async fn seal_lineage_on_delete_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = ?2 \
         WHERE destination_session_id = ?1 AND state <> 'deleted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("mark SQLite deleted duplicate receipt for {session_id}"))?;

    let max_before: Option<i64> = sql::query_scalar(
        "SELECT MAX(before_seq) FROM session_lineage_edges \
         WHERE parent_session_id = ?1 AND segment_id IS NULL AND NOT display_detached \
           AND child_session_id IN (SELECT id FROM sessions WHERE id <> ?1)",
    )
    .bind(session_id)
    .fetch_one(&mut **tx)
    .await
    .with_context(|| format!("check SQLite child lineage prefixes on delete for {session_id}"))?;
    if let Some(max_before) = max_before {
        seal_session_prefix_sqlite(tx, session_id, max_before, "delete", now_ms).await?;
    }
    Ok(())
}

async fn seal_session_prefix_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    max_before: i64,
    reason: &str,
    now_ms: i64,
) -> Result<()> {
    // The ledger holds its rows for each fork, and those here are old.
    if crate::store::transcripts::has_moved(tx, session_id).await? {
        return Ok(());
    }
    let meta: Option<(String, String, String)> = sql::query_as(
        "SELECT COALESCE(owner_user_id, ''), title, provider FROM sessions WHERE id = ?1",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .with_context(|| format!("read SQLite session metadata for lineage archive {session_id}"))?;
    let Some((owner_user_id, title, provider)) = meta else {
        return Ok(());
    };
    let segment_id = next_segment_id(session_id, now_ms, reason);
    sql::query(
        "INSERT INTO archived_lineage_segments \
         (segment_id, source_session_id, owner_user_id, title, provider, before_seq, reason, created_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?7, ?8)",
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
    .with_context(|| format!("INSERT SQLite archived_lineage_segments {segment_id}"))?;

    if max_before > 0 {
        sql::query(
            "INSERT INTO archived_lineage_events (segment_id, seq, ts_ms, payload) \
             SELECT ?1, seq, ts_ms, payload FROM events WHERE session_id = ?2 AND seq < ?3",
        )
        .bind(&segment_id)
        .bind(session_id)
        .bind(max_before)
        .execute(&mut **tx)
        .await
        .with_context(|| format!("copy SQLite events into archived_lineage_events {segment_id}"))?;
    }

    sql::query(
        "UPDATE session_lineage_edges \
         SET segment_id = ?1, edge_version = edge_version + 1 \
         WHERE parent_session_id = ?2 AND segment_id IS NULL AND NOT display_detached \
           AND before_seq <= ?3",
    )
    .bind(&segment_id)
    .bind(session_id)
    .bind(max_before)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("attach SQLite archived segment {segment_id}"))?;
    Ok(())
}

async fn gc_unreferenced_segments_sqlite(tx: &mut Transaction<'_, Sqlite>) -> Result<()> {
    sql::query(
        "DELETE FROM archived_lineage_segments \
         WHERE segment_id NOT IN ( \
           SELECT segment_id FROM session_lineage_edges WHERE segment_id IS NOT NULL \
         )",
    )
    .execute(&mut **tx)
    .await
    .context("GC unreferenced SQLite archived lineage segments")?;
    Ok(())
}

/// Canonical lock order (BEGIN IMMEDIATE): expired candidate sessions in
/// ascending id order, then the approvals they own, then the `session_work`
/// recheck that yields the purge set, and its conditions in SQL.
async fn lock_purge_candidates_sqlite<'a>(
    store: &crate::store::Store,
    storage: &'a SqliteStorage,
    retention_ms: i64,
    now_ms: i64,
) -> Result<(
    sqlx::Transaction<'a, sqlx::Sqlite>,
    Vec<String>,
    HashMap<String, Prepared>,
    String,
)> {
    let moved = store.moved_work(None, now_ms).await?;
    let guards = crate::store::session_work::work_purge_guards(&moved);
    let select_sql = format!(
        "SELECT id FROM sessions WHERE deleted_at_ms IS NOT NULL \
         AND COALESCE(purge_after_at_ms, deleted_at_ms + ?1) <= ?2 {} ORDER BY id",
        crate::store::session_work::NO_PENDING_PLUGIN_UNINSTALL
    );
    let (mut tx, candidates, prepared) =
        Box::pin(crate::store::eval_sources::pre_delete::begin_purge_sqlite(
            store,
            &storage.pool,
            &select_sql,
            retention_ms,
            now_ms,
        ))
        .await?;
    crate::store::managed_calls::expire_approvals_for_locked_sqlite(&mut tx, &candidates, now_ms)
        .await?;
    let mut purging: Vec<String> = if candidates.is_empty() {
        Vec::new()
    } else {
        sql::query_scalar(&format!(
            "SELECT id FROM sessions WHERE id IN (SELECT value FROM json_each(?1)) {guards} ORDER BY id"
        ))
        .bind(serde_json::to_string(&candidates)?)
        .fetch_all(&mut *tx)
        .await
        .context("recheck SQLite purge candidates against session_work")?
    };
    let kept = moved.keeps();
    purging.retain(|id| !kept.contains(id.as_str()));
    Ok((tx, purging, prepared, guards))
}

/// What sessions that stay show of the purged ones.
async fn seal_purged_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    purging: &[String],
    now_ms: i64,
) -> Result<()> {
    let to_archive: Vec<(String, i64)> = if purging.is_empty() {
        Vec::new()
    } else {
        sql::query_as(
            "WITH purging(id) AS (SELECT value FROM json_each(?1)) \
             SELECT e.parent_session_id, MAX(e.before_seq) \
             FROM session_lineage_edges AS e \
             WHERE e.parent_session_id IN (SELECT id FROM purging) \
               AND e.segment_id IS NULL \
               AND NOT e.display_detached \
               AND e.child_session_id IN ( \
                 SELECT id FROM sessions WHERE id NOT IN (SELECT id FROM purging) \
               ) \
             GROUP BY e.parent_session_id",
        )
        .bind(serde_json::to_string(purging)?)
        .fetch_all(&mut **tx)
        .await
        .context("compute SQLite display-reachable lineage ancestors before purge")?
    };

    for (session_id, max_before) in to_archive {
        seal_session_prefix_sqlite(tx, &session_id, max_before, "purge", now_ms).await?;
    }
    Ok(())
}

/// Everything else that ends with these sessions, in the transaction that has deleted them.
async fn after_delete_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    purged: &[(String, Option<String>)],
    purging_json: &str,
    now_ms: i64,
    natives: impl Fn(&str) -> Vec<PurgedSessionNativeScope>,
) -> Result<()> {
    let purged_json = serde_json::to_string(&purged.iter().map(|(id, _)| id).collect::<Vec<_>>())?;
    // Unlike intents, old route receipts have no cascading session key.
    // Only a moved outbox has retained copies to purge here.
    sql::query("DELETE FROM route_receipts WHERE EXISTS (
            SELECT 1 FROM agent_api_operations WHERE owner_user_id='matrix.moved'
            AND parent_session_id='' AND operation_id='outbox' AND request_hash LIKE 'moved:%')
            AND (parent_session_id IN (SELECT value FROM json_each(?1))
            OR (execution_kind='delegation' AND execution_id IN (SELECT value FROM json_each(?1))))")
        .bind(&purged_json)
        .execute(&mut **tx)
        .await?;
    sql::query(
        "DELETE FROM prompt_dispatches WHERE session_id IN (SELECT value FROM json_each(?1))",
    )
    .bind(&purged_json)
    .execute(&mut **tx)
    .await
    .context("purge SQLite prompt_dispatches of purged sessions")?;
    crate::store::session_pinned_docs::purge_session_pins_sqlite(tx, purged, now_ms).await?;
    for (session_id, _) in purged {
        for scope in &natives(session_id) {
            crate::store::native_conversation_purges::writers::enqueue_purged_session_scope_sqlite(
                tx, scope, now_ms,
            )
            .await?;
        }
    }
    sql::query(
        "UPDATE session_duplicate_receipts SET state = 'deleted', updated_at_ms = ?2 \
         WHERE destination_session_id IN (SELECT value FROM json_each(?1)) \
           AND destination_session_id NOT IN (SELECT id FROM sessions) \
           AND state <> 'deleted'",
    )
    .bind(purging_json)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .context("mark SQLite purged duplicate receipts deleted")?;
    Ok(())
}

/// Delete one session whose purge the ledger has decided. Its rows here can be old, so
/// nothing about its worktree and its conversations is read from them. `deleted_at_ms` if
/// it has to be this very deletion. The facts of its turns are in another file and are
/// kept before `tx` begins, see `begin_purge_of`.
pub(super) async fn delete_decided_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    id: &str,
    deleted_at_ms: Option<i64>,
    rest: &Rest,
    now_ms: i64,
) -> Result<()> {
    let purging = [id.to_owned()];
    seal_purged_sqlite(tx, &purging, now_ms).await?;
    let purged: Vec<(String, Option<String>)> = sql::query_as(
        "DELETE FROM sessions WHERE id=$1 AND ($2 IS NULL OR deleted_at_ms=$2) \
         RETURNING id, owner_user_id",
    )
    .bind(id)
    .bind(deleted_at_ms)
    .fetch_all(&mut **tx)
    .await
    .context("delete a session that was purged in the ledger")?;
    ensure!(purged.len() == 1, "the deleted session is not there");
    super::worktree_deletions::put_sqlite(tx, id, rest.worktree.as_ref()).await?;
    let purging = serde_json::to_string(&purging)?;
    after_delete_sqlite(tx, &purged, &purging, now_ms, |_| rest.natives.clone()).await?;
    gc_lineage_edges_sqlite(tx).await
}

/// See `purge_deleted_pg`. Uses `BEGIN IMMEDIATE` so WAL write upgrades never
/// fail with `SQLITE_BUSY_SNAPSHOT` under ordinary concurrent writes.
pub(in crate::store) async fn purge_deleted_sqlite(
    store: &crate::store::Store,
    storage: &SqliteStorage,
    retention_days: i64,
) -> Result<u64> {
    let now_ms = Utc::now().timestamp_millis();
    let retention_ms = retention_days.saturating_mul(86_400_000);
    let (mut tx, purging, prepared, guards) =
        lock_purge_candidates_sqlite(store, storage, retention_ms, now_ms).await?;

    let purging_json = serde_json::to_string(&purging)?;
    seal_purged_sqlite(&mut tx, &purging, now_ms).await?;
    let mut native_scopes = std::collections::HashMap::new();
    for session_id in &purging {
        let scopes =
            crate::store::native_conversation_purges::writers::collect_purging_session_scope_sqlite(
                &mut tx, session_id, prepared.get(session_id).and_then(Prepared::children),
            )
            .await?;
        native_scopes.insert(session_id.clone(), scopes);
    }

    let purged_count = if purging.is_empty() {
        0
    } else {
        let delete_sql = format!(
            "DELETE FROM sessions WHERE id IN (SELECT value FROM json_each(?1)) \
             AND deleted_at_ms IS NOT NULL \
             AND COALESCE(purge_after_at_ms, deleted_at_ms + ?2) <= ?3 \
             {guards} RETURNING id, owner_user_id, machine_id, execution_binding, {ISOLATED_WEB}"
        );
        let rows = sql::query_as(&delete_sql)
            .bind(&purging_json)
            .bind(retention_ms)
            .bind(now_ms)
            .fetch_all(&mut *tx)
            .await
            .context("purge soft-deleted SQLite sessions")?;
        let actually_purged = super::worktree_deletions::archive_sqlite(&mut tx, rows).await?;
        after_delete_sqlite(&mut tx, &actually_purged, &purging_json, now_ms, |id| {
            native_scopes.get(id).cloned().unwrap_or_default()
        })
        .await?;
        u64::try_from(actually_purged.len()).unwrap_or(0)
    };

    gc_lineage_edges_sqlite(&mut tx).await?;
    sql::commit(tx).await?;
    prune_sqlite_artifacts(store, storage).await?;
    Ok(purged_count)
}

async fn gc_lineage_edges_sqlite(tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>) -> Result<()> {
    sql::query(
        "UPDATE session_lineage_edges \
         SET segment_id = NULL, \
             display_detached = CASE WHEN child_session_id NOT IN (SELECT id FROM sessions) THEN 1 ELSE display_detached END, \
             edge_version = edge_version + 1 \
         WHERE (segment_id IS NOT NULL AND (display_detached OR child_session_id NOT IN (SELECT id FROM sessions))) \
            OR (NOT display_detached AND child_session_id NOT IN (SELECT id FROM sessions))",
    )
    .execute(&mut **tx)
    .await
    .context("detach SQLite segments from non-display-reachable edges")?;

    sql::query(
        "DELETE FROM session_lineage_edges \
         WHERE hop_order > 1 \
           AND (display_detached OR child_session_id NOT IN (SELECT id FROM sessions))",
    )
    .execute(&mut **tx)
    .await
    .context("GC unreachable SQLite deeper lineage display edges")?;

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
    .context("GC unreachable SQLite auth lineage edges")?;

    gc_unreferenced_segments_sqlite(tx).await?;
    Ok(())
}

/// The sessions are purged all the same; the next sweep asks again.
fn keep_all(error: &anyhow::Error) {
    tracing::warn!(
        error = format!("{error:#}"),
        "no image is collected: the ledger cannot be read"
    );
}

async fn prune_sqlite_artifacts(
    store: &crate::store::Store,
    storage: &SqliteStorage,
) -> Result<()> {
    // The ledger is read before and after the rows here: a transcript that
    // moves in between, either way, is seen on one side at least.
    let mut referenced = match store.ledger_images(storage).await {
        Ok(images) => images,
        Err(error) => {
            keep_all(&error);
            return Ok(());
        }
    };
    let mut rows = sql::query(
        "SELECT DISTINCT tree.value AS reference \
         FROM events \
         CROSS JOIN json_tree(events.payload) AS tree \
         WHERE instr(events.payload, '/api/artifacts/') > 0 \
         AND tree.type = 'text' AND tree.value LIKE '/api/artifacts/%' \
         UNION SELECT DISTINCT tree.value AS reference \
         FROM archived_lineage_events \
         CROSS JOIN json_tree(archived_lineage_events.payload) AS tree \
         WHERE instr(archived_lineage_events.payload, '/api/artifacts/') > 0 \
         AND tree.type = 'text' AND tree.value LIKE '/api/artifacts/%' \
         UNION SELECT json_extract(image.value, '$.url') AS reference \
         FROM managed_agent_calls CROSS JOIN json_each(document, '$.result.artifacts') AS image \
         WHERE json_type(image.value, '$.url') = 'text'",
    )
    .fetch(&storage.pool);
    while let Some(row) = rows
        .try_next()
        .await
        .context("scan retained SQLite artifact references")?
    {
        let reference: String = row.try_get("reference")?;
        crate::artifacts::collect_references(
            &serde_json::Value::String(reference),
            &mut referenced,
        );
    }
    drop(rows);
    // Live widget documents are parsed here, like on PostgreSQL, so no
    // stored widget can fail the sweep.
    crate::store::session_widgets::collect_live_widget_references_sqlite(
        &storage.pool,
        &mut referenced,
    )
    .await
    .context("scan live widget artifact references")?;
    match store.ledger_images(storage).await {
        Ok(images) => referenced.extend(images),
        Err(error) => {
            keep_all(&error);
            return Ok(());
        }
    }
    if let Err(error) = store.home_widget_images(&mut referenced).await {
        // An unreadable document may be the only reference to any image.
        keep_all(&error);
        return Ok(());
    }
    match store.moved_call_images().await {
        Ok(images) => {
            for image in images.into_iter().map(serde_json::Value::String) {
                crate::artifacts::collect_references(&image, &mut referenced);
            }
        }
        Err(error) => {
            keep_all(&error);
            return Ok(());
        }
    }
    // Versions of cleared widgets (a predecessor's Clear leaves them) are
    // deleted with their bytes; HTML versions hold no artifacts.
    let artifacts_removed = storage
        .artifacts
        .prune_unreferenced(&referenced, Duration::from_hours(24))
        .context("prune unreferenced SQLite event artifacts")?;
    if artifacts_removed > 0 {
        tracing::info!(
            artifacts_removed,
            "purged unreferenced SQLite event artifacts"
        );
    }
    Ok(())
}
