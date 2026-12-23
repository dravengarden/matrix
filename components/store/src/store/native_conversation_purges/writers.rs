//! Transactional store-writer hooks for native conversation GC:
//! - Hard-delete scope capture & enqueue (`purge_deleted`)
//! - Root UUID ownership tracking (`update_agent_session_id`,
//!   `apply_session_metadata_batch`): a replaced root is only registered
//! - Release of every conversation on the owner's Clear (`clear_conversation_inner`)
//! - Transactional `'purging'` claim enforcement on all reference writers
//!   (`update_agent_session_id`, `apply_session_metadata_batch`,
//!   `upsert_subagent_events`, `upsert_event_batch`, `put_setting` for `session_fork:*`)
//! - Explicit rearming of `'deferred'` purge rows when references are released.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};
use sqlx::{Postgres, Sqlite, Transaction};
use std::collections::{BTreeMap, BTreeSet};

use super::children::{Children, named_children};
use super::queries::{resolve_fork_scopes_pg, resolve_fork_scopes_sqlite};
use super::{
    DEFERRED_RECHECK_MS, NativeConversationPurgeConflictError, PurgedSessionNativeScope,
    canonical_uuid, collect_candidate_uuids, extract_fork_source_uuid, fork_setting_is_active,
    purge_operation_id, supports_native_conversation_purge, uuid_advisory_lock_key,
};
use crate::model::settings_keys::SESSION_FORK_PREFIX;
use crate::store::Store;
use crate::store::transcript_steps::{SEGMENTS, Segments};
use crate::store::transcripts::Within;
use crate::transcript_anchors::{SUBAGENT_PREFIX, SUBAGENT_UPDATE};

async fn lock_uuid_pg(tx: &mut Transaction<'_, Postgres>, uuid: &str) -> Result<()> {
    sql::query("SELECT pg_advisory_xact_lock($1)")
        .bind(uuid_advisory_lock_key(uuid))
        .execute(&mut **tx)
        .await
        .context("acquire PG native conversation advisory lock")?;
    Ok(())
}

async fn ensure_not_purging_pg(
    tx: &mut Transaction<'_, Postgres>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    native_id: &str,
) -> Result<()> {
    lock_uuid_pg(tx, native_id).await?;
    let active: bool = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM native_conversation_purges \
           WHERE machine_id = $1 AND provider_id = $2 AND account_id = $3 \
             AND native_conversation_id = $4 AND state = 'purging' \
         )",
    )
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(native_id)
    .fetch_one(&mut **tx)
    .await
    .context("check PG active native purge claim")?;
    if active {
        return Err(anyhow::Error::new(
            NativeConversationPurgeConflictError::new(native_id),
        ));
    }
    Ok(())
}

async fn ensure_not_purging_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    native_id: &str,
) -> Result<()> {
    let active: i64 = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM native_conversation_purges \
           WHERE machine_id = ?1 AND provider_id = ?2 AND account_id = ?3 \
             AND native_conversation_id = ?4 AND state = 'purging' \
         )",
    )
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(native_id)
    .fetch_one(&mut **tx)
    .await
    .context("check SQLite active native purge claim")?;
    if active != 0 {
        return Err(anyhow::Error::new(
            NativeConversationPurgeConflictError::new(native_id),
        ));
    }
    Ok(())
}

/// Why a conversation leaves its session, and so how its row starts.
#[derive(Clone, Copy)]
struct Release {
    state: &'static str,
    due_at_ms: i64,
    now_ms: i64,
}

impl Release {
    /// The owner cleared the session, or it is gone for good.
    const fn ended(now_ms: i64) -> Self {
        Self {
            state: "pending",
            due_at_ms: now_ms,
            now_ms,
        }
    }

    /// Another conversation took its place. The session still exists, so the
    /// row only registers it.
    const fn replaced(now_ms: i64) -> Self {
        Self {
            state: "deferred",
            due_at_ms: now_ms.saturating_add(DEFERRED_RECHECK_MS),
            now_ms,
        }
    }
}

async fn enqueue_one_and_rearm_pg(
    tx: &mut Transaction<'_, Postgres>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    source_session_id: &str,
    native_id: &str,
    release: Release,
) -> Result<()> {
    let operation_id = purge_operation_id(
        machine_id,
        provider_id,
        account_id,
        source_session_id,
        native_id,
    );
    // Before the row of this session is written, so that a replaced one stays.
    rearm_deferred_pg(
        tx,
        machine_id,
        provider_id,
        account_id,
        native_id,
        release.now_ms,
    )
    .await?;
    sql::query(
        "INSERT INTO native_conversation_purges \
         (operation_id, machine_id, provider_id, account_id, source_session_id, \
          native_conversation_id, state, attempts, next_attempt_at_ms, created_at_ms, updated_at_ms) \
         VALUES ($1, $2, $3, $4, $5, $6, $8, 0, $9, $7, $7) \
         ON CONFLICT (operation_id) DO UPDATE \
         SET state = CASE WHEN native_conversation_purges.state = 'deferred' THEN EXCLUDED.state ELSE native_conversation_purges.state END, \
             next_attempt_at_ms = CASE WHEN native_conversation_purges.state = 'deferred' THEN EXCLUDED.next_attempt_at_ms ELSE native_conversation_purges.next_attempt_at_ms END, \
             updated_at_ms = CASE WHEN native_conversation_purges.state = 'deferred' THEN EXCLUDED.updated_at_ms ELSE native_conversation_purges.updated_at_ms END",
    )
    .bind(&operation_id)
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(source_session_id)
    .bind(native_id)
    .bind(release.now_ms)
    .bind(release.state)
    .bind(release.due_at_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("enqueue PG native purge {operation_id}"))?;
    Ok(())
}

async fn enqueue_one_and_rearm_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    source_session_id: &str,
    native_id: &str,
    release: Release,
) -> Result<()> {
    let operation_id = purge_operation_id(
        machine_id,
        provider_id,
        account_id,
        source_session_id,
        native_id,
    );
    // Before the row of this session is written, so that a replaced one stays.
    rearm_deferred_sqlite(
        tx,
        machine_id,
        provider_id,
        account_id,
        native_id,
        release.now_ms,
    )
    .await?;
    sql::query(
        "INSERT INTO native_conversation_purges \
         (operation_id, machine_id, provider_id, account_id, source_session_id, \
          native_conversation_id, state, attempts, next_attempt_at_ms, created_at_ms, updated_at_ms) \
         VALUES (?1, ?2, ?3, ?4, ?5, ?6, ?8, 0, ?9, ?7, ?7) \
         ON CONFLICT (operation_id) DO UPDATE \
         SET state = CASE WHEN native_conversation_purges.state = 'deferred' THEN excluded.state ELSE native_conversation_purges.state END, \
             next_attempt_at_ms = CASE WHEN native_conversation_purges.state = 'deferred' THEN excluded.next_attempt_at_ms ELSE native_conversation_purges.next_attempt_at_ms END, \
             updated_at_ms = CASE WHEN native_conversation_purges.state = 'deferred' THEN excluded.updated_at_ms ELSE native_conversation_purges.updated_at_ms END",
    )
    .bind(&operation_id)
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(source_session_id)
    .bind(native_id)
    .bind(release.now_ms)
    .bind(release.state)
    .bind(release.due_at_ms)
    .execute(&mut **tx)
    .await
    .with_context(|| format!("enqueue SQLite native purge {operation_id}"))?;
    Ok(())
}

pub(in crate::store) async fn rearm_deferred_pg(
    tx: &mut Transaction<'_, Postgres>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    native_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE native_conversation_purges \
         SET state = 'pending', next_attempt_at_ms = $5, updated_at_ms = $5 \
         WHERE machine_id = $1 AND provider_id = $2 AND account_id = $3 \
           AND native_conversation_id = $4 AND state = 'deferred'",
    )
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(native_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .context("rearm PG deferred native purges")?;
    Ok(())
}

pub(in crate::store) async fn rearm_deferred_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    native_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE native_conversation_purges \
         SET state = 'pending', next_attempt_at_ms = ?5, updated_at_ms = ?5 \
         WHERE machine_id = ?1 AND provider_id = ?2 AND account_id = ?3 \
           AND native_conversation_id = ?4 AND state = 'deferred'",
    )
    .bind(machine_id)
    .bind(provider_id)
    .bind(account_id)
    .bind(native_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await
    .context("rearm SQLite deferred native purges")?;
    Ok(())
}

macro_rules! collect_scopes {
    ($name:ident, $db:ty) => {
        /// `moved`: the children that a moved session names, read before `tx`.
        pub(in crate::store) async fn $name(
            tx: &mut Transaction<'_, $db>,
            session_id: &str,
            moved: Option<&Children>,
        ) -> Result<Vec<PurgedSessionNativeScope>> {
            let agents: Vec<(i32, String, String, String, Option<String>)> = sql::query_as(
                "SELECT a.agent_no, s.machine_id, a.provider, a.provider_account_id, a.agent_session_id FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE s.id=$1"
            ).bind(session_id).fetch_all(&mut **tx).await?;
            let mut scopes = Vec::new();
            if !agents.iter().any(|(_, _, provider, account, _)| supports_native_conversation_purge(provider, account)) {
                return Ok(scopes);
            }
            let segments = Segments(sql::query_as(SEGMENTS).bind(session_id).fetch_all(&mut **tx).await?);
            let named = match Store::transcript_in(&mut **tx, session_id).await? {
                Within::Here(mut rows) => named_children(&mut rows, &segments).await?,
                Within::Moved => moved.cloned().with_context(|| {
                    format!("transcript_unavailable: the children of {session_id} are not known")
                })?,
            };
            for (agent_no, machine_id, provider_id, account_id, root) in agents {
                if !supports_native_conversation_purge(&provider_id, &account_id) { continue; }
                let roots: Vec<String> = sql::query_scalar("SELECT native_conversation_id FROM session_native_conversations WHERE session_id=$1 AND agent_no=$2")
                    .bind(session_id).bind(agent_no).fetch_all(&mut **tx).await?;
                let children: Vec<String> = sql::query_scalar("SELECT DISTINCT child_id FROM subagent_events WHERE session_id=$1 AND agent_no=$2")
                    .bind(session_id).bind(agent_no).fetch_all(&mut **tx).await?;
                let named = named.iter().filter(|(agent, _)| *agent == agent_no);
                let named = named.map(|(_, child)| child.clone()).collect();
                scopes.push(PurgedSessionNativeScope {
                    agent_no, machine_id, provider_id, account_id, session_id: session_id.to_owned(),
                    native_ids: collect_candidate_uuids(root, roots, children, named),
                });
            }
            Ok(scopes)
        }
    }
}
collect_scopes!(collect_purging_session_scope_pg, Postgres);
collect_scopes!(collect_purging_session_scope_sqlite, Sqlite);

pub(in crate::store) async fn enqueue_purged_session_scope_pg(
    tx: &mut Transaction<'_, Postgres>,
    scope: &PurgedSessionNativeScope,
    now_ms: i64,
) -> Result<()> {
    for native_id in &scope.native_ids {
        enqueue_one_and_rearm_pg(
            tx,
            &scope.machine_id,
            &scope.provider_id,
            &scope.account_id,
            &scope.session_id,
            native_id,
            Release::ended(now_ms),
        )
        .await?;
    }
    Ok(())
}

pub(in crate::store) async fn enqueue_purged_session_scope_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    scope: &PurgedSessionNativeScope,
    now_ms: i64,
) -> Result<()> {
    for native_id in &scope.native_ids {
        enqueue_one_and_rearm_sqlite(
            tx,
            &scope.machine_id,
            &scope.provider_id,
            &scope.account_id,
            &scope.session_id,
            native_id,
            Release::ended(now_ms),
        )
        .await?;
    }
    Ok(())
}

pub(in crate::store) async fn track_agent_session_id_change_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
    new_agent_session_id: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let row: Option<(String, String, String, Option<String>, i32)> = sql::query_as(
        "SELECT machine_id, provider, provider_account_id, agent_session_id, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=sessions.id AND state='active'),1) \
         FROM sessions WHERE id = $1 FOR UPDATE",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .context("read PG session before agent_session_id update")?;
    let Some((machine_id, provider_id, account_id, old_agent_session_id, agent_no)) = row else {
        return Ok(());
    };
    if !supports_native_conversation_purge(&provider_id, &account_id) {
        return Ok(());
    }
    let new_uuid = new_agent_session_id.and_then(canonical_uuid);
    let old_uuid = old_agent_session_id.as_deref().and_then(canonical_uuid);
    if let Some(new_id) = &new_uuid {
        ensure_not_purging_pg(tx, &machine_id, &provider_id, &account_id, new_id).await?;
        let tracked = sql::query(
            "INSERT INTO session_native_conversations(session_id, native_conversation_id, created_at_ms, released_at_ms, agent_no) \
             VALUES ($1, $2, $3, NULL, $4) \
             ON CONFLICT (session_id, native_conversation_id) DO UPDATE SET released_at_ms = NULL, cleared_at_ms = NULL WHERE session_native_conversations.agent_no = excluded.agent_no",
        )
        .bind(session_id)
        .bind(new_id)
        .bind(now_ms)
        .bind(agent_no)
        .execute(&mut **tx)
        .await
        .context("record PG session native root")?;
        anyhow::ensure!(
            tracked.rows_affected() == 1,
            "native conversation belongs to another agent"
        );
    }
    if let Some(old_id) = &old_uuid
        && new_uuid.as_deref() != Some(old_id.as_str())
    {
        let tracked = sql::query(
            "INSERT INTO session_native_conversations(session_id, native_conversation_id, created_at_ms, released_at_ms, agent_no) \
             VALUES ($1, $2, $3, $3, $4) \
             ON CONFLICT (session_id, native_conversation_id) DO UPDATE SET released_at_ms = $3 WHERE session_native_conversations.agent_no = excluded.agent_no",
        )
        .bind(session_id)
        .bind(old_id)
        .bind(now_ms)
        .bind(agent_no)
        .execute(&mut **tx)
        .await
        .context("mark PG released session native root")?;
        anyhow::ensure!(
            tracked.rows_affected() == 1,
            "native conversation belongs to another agent"
        );
        enqueue_one_and_rearm_pg(
            tx,
            &machine_id,
            &provider_id,
            &account_id,
            session_id,
            old_id,
            Release::replaced(now_ms),
        )
        .await?;
    }
    Ok(())
}

pub(in crate::store) async fn track_agent_session_id_change_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    new_agent_session_id: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    let row: Option<(String, String, String, Option<String>, i32)> = sql::query_as(
        "SELECT machine_id, provider, provider_account_id, agent_session_id, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=sessions.id AND state='active'),1) \
         FROM sessions WHERE id = ?1",
    )
    .bind(session_id)
    .fetch_optional(&mut **tx)
    .await
    .context("read SQLite session before agent_session_id update")?;
    let Some((machine_id, provider_id, account_id, old_agent_session_id, agent_no)) = row else {
        return Ok(());
    };
    if !supports_native_conversation_purge(&provider_id, &account_id) {
        return Ok(());
    }
    let new_uuid = new_agent_session_id.and_then(canonical_uuid);
    let old_uuid = old_agent_session_id.as_deref().and_then(canonical_uuid);
    if let Some(new_id) = &new_uuid {
        ensure_not_purging_sqlite(tx, &machine_id, &provider_id, &account_id, new_id).await?;
        let tracked = sql::query(
            "INSERT INTO session_native_conversations(session_id, native_conversation_id, created_at_ms, released_at_ms, agent_no) \
             VALUES (?1, ?2, ?3, NULL, ?4) \
             ON CONFLICT (session_id, native_conversation_id) DO UPDATE SET released_at_ms = NULL, cleared_at_ms = NULL WHERE session_native_conversations.agent_no = excluded.agent_no",
        )
        .bind(session_id)
        .bind(new_id)
        .bind(now_ms)
        .bind(agent_no)
        .execute(&mut **tx)
        .await
        .context("record SQLite session native root")?;
        anyhow::ensure!(
            tracked.rows_affected() == 1,
            "native conversation belongs to another agent"
        );
    }
    if let Some(old_id) = &old_uuid
        && new_uuid.as_deref() != Some(old_id.as_str())
    {
        let tracked = sql::query(
            "INSERT INTO session_native_conversations(session_id, native_conversation_id, created_at_ms, released_at_ms, agent_no) \
             VALUES (?1, ?2, ?3, ?3, ?4) \
             ON CONFLICT (session_id, native_conversation_id) DO UPDATE SET released_at_ms = ?3 WHERE session_native_conversations.agent_no = excluded.agent_no",
        )
        .bind(session_id)
        .bind(old_id)
        .bind(now_ms)
        .bind(agent_no)
        .execute(&mut **tx)
        .await
        .context("mark SQLite released session native root")?;
        anyhow::ensure!(
            tracked.rows_affected() == 1,
            "native conversation belongs to another agent"
        );
        enqueue_one_and_rearm_sqlite(
            tx,
            &machine_id,
            &provider_id,
            &account_id,
            session_id,
            old_id,
            Release::replaced(now_ms),
        )
        .await?;
    }
    Ok(())
}

pub(in crate::store) async fn enqueue_released_on_clear_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
    clearing_transcript: bool,
    clearing_root: bool,
    moved: Option<&Children>,
    now_ms: i64,
) -> Result<()> {
    if !clearing_transcript {
        if clearing_root {
            track_agent_session_id_change_pg(tx, session_id, None, now_ms).await?;
        }
        return Ok(());
    }
    let scopes = collect_purging_session_scope_pg(tx, session_id, moved).await?;
    // Full Clear releases attributed children and roots. The historical
    // transcript-only store primitive still preserves an explicitly retained root.
    let active: Option<(i32, Option<String>)> = sql::query_as(
        "SELECT agent_no, agent_session_id FROM session_agents WHERE session_id=$1 AND state='active'"
    ).bind(session_id).fetch_optional(&mut **tx).await?;
    for scope in scopes {
        for id in &scope.native_ids {
            if !clearing_root
                && active.as_ref().is_some_and(|(number, root)| {
                    *number == scope.agent_no && root.as_deref() == Some(id)
                })
            {
                continue;
            }
            sql::query("INSERT INTO session_native_conversations(session_id,native_conversation_id,created_at_ms,released_at_ms,cleared_at_ms,agent_no) VALUES ($1,$2,$3,$3,$3,$4) ON CONFLICT(session_id,native_conversation_id) DO UPDATE SET released_at_ms=excluded.released_at_ms,cleared_at_ms=excluded.cleared_at_ms WHERE session_native_conversations.agent_no=excluded.agent_no")
                .bind(session_id).bind(id).bind(now_ms).bind(scope.agent_no).execute(&mut **tx).await?;
            enqueue_one_and_rearm_pg(
                tx,
                &scope.machine_id,
                &scope.provider_id,
                &scope.account_id,
                session_id,
                id,
                Release::ended(now_ms),
            )
            .await?;
        }
    }
    if clearing_root {
        sql::query("UPDATE session_agents SET agent_session_id=NULL WHERE session_id=$1")
            .bind(session_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

pub(in crate::store) async fn enqueue_released_on_clear_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    clearing_transcript: bool,
    clearing_root: bool,
    moved: Option<&Children>,
    now_ms: i64,
) -> Result<()> {
    if !clearing_transcript {
        if clearing_root {
            track_agent_session_id_change_sqlite(tx, session_id, None, now_ms).await?;
        }
        return Ok(());
    }
    let scopes = collect_purging_session_scope_sqlite(tx, session_id, moved).await?;
    // Full Clear releases attributed children and roots. The historical
    // transcript-only store primitive still preserves an explicitly retained root.
    let active: Option<(i32, Option<String>)> = sql::query_as(
        "SELECT agent_no, agent_session_id FROM session_agents WHERE session_id=$1 AND state='active'"
    ).bind(session_id).fetch_optional(&mut **tx).await?;
    for scope in scopes {
        for id in &scope.native_ids {
            if !clearing_root
                && active.as_ref().is_some_and(|(number, root)| {
                    *number == scope.agent_no && root.as_deref() == Some(id)
                })
            {
                continue;
            }
            sql::query("INSERT INTO session_native_conversations(session_id,native_conversation_id,created_at_ms,released_at_ms,cleared_at_ms,agent_no) VALUES ($1,$2,$3,$3,$3,$4) ON CONFLICT(session_id,native_conversation_id) DO UPDATE SET released_at_ms=excluded.released_at_ms,cleared_at_ms=excluded.cleared_at_ms WHERE session_native_conversations.agent_no=excluded.agent_no")
                .bind(session_id).bind(id).bind(now_ms).bind(scope.agent_no).execute(&mut **tx).await?;
            enqueue_one_and_rearm_sqlite(
                tx,
                &scope.machine_id,
                &scope.provider_id,
                &scope.account_id,
                session_id,
                id,
                Release::ended(now_ms),
            )
            .await?;
        }
    }
    if clearing_root {
        sql::query("UPDATE session_agents SET agent_session_id=NULL WHERE session_id=$1")
            .bind(session_id)
            .execute(&mut **tx)
            .await?;
    }
    Ok(())
}

/// Extract canonical subagent conversation UUIDs from the EXACT persisted
/// `strip_nul`-normalized event payloads and anchors about to be written, so
/// malformed pre-normalization fields (such as embedded NUL bytes) can never
/// slip past the `'purging'` guard and materialize a canonical UUID on disk.
pub(in crate::store) fn extract_persisted_batch_child_uuids(
    persisted_events: &[(&crate::model::Envelope, i64, serde_json::Value)],
    anchors: &[crate::transcript_anchors::AnchorWrite],
) -> BTreeMap<String, BTreeSet<String>> {
    let mut by_session: BTreeMap<String, BTreeSet<String>> = BTreeMap::new();
    for anchor in anchors {
        if let Some(raw) = anchor.key.strip_prefix(SUBAGENT_PREFIX)
            && let Some(uuid) = canonical_uuid(raw)
        {
            by_session
                .entry(anchor.session_id.clone())
                .or_default()
                .insert(uuid);
        }
    }
    for (env, _, payload) in persisted_events {
        if let Some(update) = payload.get("update")
            && update
                .get("sessionUpdate")
                .and_then(serde_json::Value::as_str)
                == Some(SUBAGENT_UPDATE)
            && let Some(uuid) = update
                .get("sessionId")
                .and_then(serde_json::Value::as_str)
                .and_then(canonical_uuid)
        {
            by_session
                .entry(env.session_id.clone())
                .or_default()
                .insert(uuid);
        }
    }
    by_session
}

pub(in crate::store) async fn guard_session_child_uuids_pg(
    tx: &mut Transaction<'_, Postgres>,
    by_session: &BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    if by_session.is_empty() {
        return Ok(());
    }
    let mut checks: BTreeMap<String, Vec<(String, String, String)>> = BTreeMap::new();
    for (session_id, uuids) in by_session {
        let row: Option<(String, String, String)> = sql::query_as(
            "SELECT s.machine_id, a.provider, a.provider_account_id FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE s.id = $1 AND a.state='active'",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await
        .context("read PG session scope for subagent purge guard")?;
        let Some((machine_id, provider_id, account_id)) = row else {
            continue;
        };
        if !supports_native_conversation_purge(&provider_id, &account_id) {
            continue;
        }
        for uuid in uuids {
            checks.entry(uuid.clone()).or_default().push((
                machine_id.clone(),
                provider_id.clone(),
                account_id.clone(),
            ));
        }
    }
    for (uuid, scopes) in checks {
        for (machine_id, provider_id, account_id) in scopes {
            ensure_not_purging_pg(tx, &machine_id, &provider_id, &account_id, &uuid).await?;
        }
    }
    Ok(())
}

pub(in crate::store) async fn guard_session_child_uuids_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    by_session: &BTreeMap<String, BTreeSet<String>>,
) -> Result<()> {
    if by_session.is_empty() {
        return Ok(());
    }
    for (session_id, uuids) in by_session {
        let row: Option<(String, String, String)> = sql::query_as(
            "SELECT s.machine_id, a.provider, a.provider_account_id FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE s.id = ?1 AND a.state='active'",
        )
        .bind(session_id)
        .fetch_optional(&mut **tx)
        .await
        .context("read SQLite session scope for subagent purge guard")?;
        let Some((machine_id, provider_id, account_id)) = row else {
            continue;
        };
        if !supports_native_conversation_purge(&provider_id, &account_id) {
            continue;
        }
        for uuid in uuids {
            ensure_not_purging_sqlite(tx, &machine_id, &provider_id, &account_id, uuid).await?;
        }
    }
    Ok(())
}

async fn guard_active_fork_setting_pg(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    value: &serde_json::Value,
) -> Result<()> {
    if !key.starts_with(SESSION_FORK_PREFIX) || !fork_setting_is_active(value) {
        return Ok(());
    }
    let Some(uuid) = extract_fork_source_uuid(value) else {
        return Ok(());
    };
    let scopes = resolve_fork_scopes_pg(tx, key, value).await?;
    lock_uuid_pg(tx, &uuid).await?;
    if scopes.is_empty() {
        let active: bool = sql::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM native_conversation_purges \
             WHERE native_conversation_id = $1 AND state = 'purging')",
        )
        .bind(&uuid)
        .fetch_one(&mut **tx)
        .await
        .context("check PG unscoped fork purge claim")?;
        if active {
            return Err(anyhow::Error::new(
                NativeConversationPurgeConflictError::new(uuid),
            ));
        }
    } else {
        for (machine_id, provider_id, account_id) in scopes {
            if supports_native_conversation_purge(&provider_id, &account_id) {
                ensure_not_purging_pg(tx, &machine_id, &provider_id, &account_id, &uuid).await?;
            }
        }
    }
    Ok(())
}

async fn rearm_fork_setting_value_pg(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let Some(uuid) = extract_fork_source_uuid(value) else {
        return Ok(());
    };
    let scopes = resolve_fork_scopes_pg(tx, key, value).await?;
    if scopes.is_empty() {
        sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'pending', next_attempt_at_ms = $2, updated_at_ms = $2 \
             WHERE native_conversation_id = $1 AND state = 'deferred'",
        )
        .bind(&uuid)
        .bind(now_ms)
        .execute(&mut **tx)
        .await
        .context("rearm PG unscoped deferred fork purges")?;
    } else {
        for (machine_id, provider_id, account_id) in scopes {
            if supports_native_conversation_purge(&provider_id, &account_id) {
                rearm_deferred_pg(tx, &machine_id, &provider_id, &account_id, &uuid, now_ms)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn rearm_after_fork_replacement_pg(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    previous: Option<&serde_json::Value>,
    new_value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let new_active = fork_setting_is_active(new_value);
    if !new_active {
        rearm_fork_setting_value_pg(tx, key, new_value, now_ms).await?;
    }
    if let Some(prev) = previous
        && let Some(prev_uuid) = extract_fork_source_uuid(prev)
        && (!new_active
            || extract_fork_source_uuid(new_value).as_deref() != Some(prev_uuid.as_str()))
    {
        rearm_fork_setting_value_pg(tx, key, prev, now_ms).await?;
    }
    Ok(())
}

async fn guard_active_fork_setting_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &serde_json::Value,
) -> Result<()> {
    if !key.starts_with(SESSION_FORK_PREFIX) || !fork_setting_is_active(value) {
        return Ok(());
    }
    let Some(uuid) = extract_fork_source_uuid(value) else {
        return Ok(());
    };
    let scopes = resolve_fork_scopes_sqlite(tx, key, value).await?;
    if scopes.is_empty() {
        let active: i64 = sql::query_scalar(
            "SELECT EXISTS (SELECT 1 FROM native_conversation_purges \
             WHERE native_conversation_id = ?1 AND state = 'purging')",
        )
        .bind(&uuid)
        .fetch_one(&mut **tx)
        .await
        .context("check SQLite unscoped fork purge claim")?;
        if active != 0 {
            return Err(anyhow::Error::new(
                NativeConversationPurgeConflictError::new(uuid),
            ));
        }
    } else {
        for (machine_id, provider_id, account_id) in scopes {
            if supports_native_conversation_purge(&provider_id, &account_id) {
                ensure_not_purging_sqlite(tx, &machine_id, &provider_id, &account_id, &uuid)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn rearm_fork_setting_value_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let Some(uuid) = extract_fork_source_uuid(value) else {
        return Ok(());
    };
    let scopes = resolve_fork_scopes_sqlite(tx, key, value).await?;
    if scopes.is_empty() {
        sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'pending', next_attempt_at_ms = ?2, updated_at_ms = ?2 \
             WHERE native_conversation_id = ?1 AND state = 'deferred'",
        )
        .bind(&uuid)
        .bind(now_ms)
        .execute(&mut **tx)
        .await
        .context("rearm SQLite unscoped deferred fork purges")?;
    } else {
        for (machine_id, provider_id, account_id) in scopes {
            if supports_native_conversation_purge(&provider_id, &account_id) {
                rearm_deferred_sqlite(tx, &machine_id, &provider_id, &account_id, &uuid, now_ms)
                    .await?;
            }
        }
    }
    Ok(())
}

async fn rearm_after_fork_replacement_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    previous: Option<&serde_json::Value>,
    new_value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let new_active = fork_setting_is_active(new_value);
    if !new_active {
        rearm_fork_setting_value_sqlite(tx, key, new_value, now_ms).await?;
    }
    if let Some(prev) = previous
        && let Some(prev_uuid) = extract_fork_source_uuid(prev)
        && (!new_active
            || extract_fork_source_uuid(new_value).as_deref() != Some(prev_uuid.as_str()))
    {
        rearm_fork_setting_value_sqlite(tx, key, prev, now_ms).await?;
    }
    Ok(())
}

pub(in crate::store) async fn rearm_on_delete_subagent_events_pg(
    tx: &mut Transaction<'_, Postgres>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    let children: Vec<(String,String,String,String)> = sql::query_as(
        "SELECT DISTINCT s.machine_id,a.provider,a.provider_account_id,e.child_id FROM subagent_events e JOIN session_agents a ON a.session_id=e.session_id AND a.agent_no=e.agent_no JOIN sessions s ON s.id=e.session_id WHERE e.session_id=$1"
    ).bind(session_id).fetch_all(&mut **tx).await?;
    for (machine_id, provider_id, account_id, child) in children {
        if supports_native_conversation_purge(&provider_id, &account_id)
            && let Some(uuid) = canonical_uuid(&child)
        {
            rearm_deferred_pg(tx, &machine_id, &provider_id, &account_id, &uuid, now_ms).await?;
        }
    }
    Ok(())
}

pub(in crate::store) async fn rearm_on_delete_subagent_events_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    let children: Vec<(String,String,String,String)> = sql::query_as(
        "SELECT DISTINCT s.machine_id,a.provider,a.provider_account_id,e.child_id FROM subagent_events e JOIN session_agents a ON a.session_id=e.session_id AND a.agent_no=e.agent_no JOIN sessions s ON s.id=e.session_id WHERE e.session_id=$1"
    ).bind(session_id).fetch_all(&mut **tx).await?;
    for (machine_id, provider_id, account_id, child) in children {
        if supports_native_conversation_purge(&provider_id, &account_id)
            && let Some(uuid) = canonical_uuid(&child)
        {
            rearm_deferred_sqlite(tx, &machine_id, &provider_id, &account_id, &uuid, now_ms)
                .await?;
        }
    }
    Ok(())
}

pub(in crate::store) async fn put_fork_setting_pg(
    pool: &sqlx::PgPool,
    key: &str,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let mut tx = sql::begin(pool).await?;
    let previous: Option<serde_json::Value> =
        sql::query_scalar("SELECT value FROM settings WHERE key = $1 FOR UPDATE")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .with_context(|| format!("read previous PG fork setting {key}"))?;
    guard_active_fork_setting_pg(&mut tx, key, value).await?;
    sql::query(
        "INSERT INTO settings(key, value, updated_at) VALUES ($1, $2, now()) \
         ON CONFLICT (key) DO UPDATE SET value = $2, updated_at = now()",
    )
    .bind(key)
    .bind(value)
    .execute(&mut *tx)
    .await
    .with_context(|| format!("UPSERT Hub setting {key}"))?;
    rearm_after_fork_replacement_pg(&mut tx, key, previous.as_ref(), value, now_ms).await?;
    sql::commit(tx).await?;
    Ok(())
}

pub(in crate::store) async fn compare_and_put_fork_setting_pg(
    pool: &sqlx::PgPool,
    key: &str,
    expected: Option<&serde_json::Value>,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<bool> {
    let mut tx = sql::begin(pool).await?;
    let previous: Option<serde_json::Value> =
        sql::query_scalar("SELECT value FROM settings WHERE key = $1 FOR UPDATE")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .with_context(|| format!("read previous PG fork setting {key}"))?;
    guard_active_fork_setting_pg(&mut tx, key, value).await?;
    let result = sql::query(
        "INSERT INTO settings(key, value, updated_at) \
         SELECT $1, $2, now() WHERE $3::jsonb IS NULL OR EXISTS (SELECT 1 FROM settings WHERE key = $1) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at = excluded.updated_at \
         WHERE settings.value = $3",
    )
    .bind(key)
    .bind(value)
    .bind(expected)
    .execute(&mut *tx)
    .await?;
    let applied = result.rows_affected() == 1;
    if applied {
        rearm_after_fork_replacement_pg(&mut tx, key, previous.as_ref(), value, now_ms).await?;
    }
    sql::commit(tx).await?;
    Ok(applied)
}

pub(in crate::store) async fn put_fork_setting_sqlite(
    pool: &sqlx::SqlitePool,
    key: &str,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<()> {
    let mut tx =
        sql::immediate(pool, "native_conversation_purges::put_fork_setting_sqlite").await?;
    let previous: Option<serde_json::Value> =
        sql::query_scalar("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .with_context(|| format!("read previous SQLite fork setting {key}"))?;
    guard_active_fork_setting_sqlite(&mut tx, key, value).await?;
    sql::query(
        "INSERT INTO settings(key, value, updated_at_ms) VALUES (?1, ?2, ?3) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, \
         updated_at_ms = excluded.updated_at_ms",
    )
    .bind(key)
    .bind(value)
    .bind(now_ms)
    .execute(&mut *tx)
    .await
    .with_context(|| format!("UPSERT SQLite Hub setting {key}"))?;
    rearm_after_fork_replacement_sqlite(&mut tx, key, previous.as_ref(), value, now_ms).await?;
    sql::commit(tx).await?;
    Ok(())
}

pub(in crate::store) async fn compare_and_put_fork_setting_sqlite(
    pool: &sqlx::SqlitePool,
    key: &str,
    expected: Option<&serde_json::Value>,
    value: &serde_json::Value,
    now_ms: i64,
) -> Result<bool> {
    let mut tx = sql::immediate(
        pool,
        "native_conversation_purges::compare_and_put_fork_setting_sqlite",
    )
    .await?;
    let previous: Option<serde_json::Value> =
        sql::query_scalar("SELECT value FROM settings WHERE key = ?1")
            .bind(key)
            .fetch_optional(&mut *tx)
            .await
            .with_context(|| format!("read previous SQLite fork setting {key}"))?;
    guard_active_fork_setting_sqlite(&mut tx, key, value).await?;
    let result = sql::query(
        "INSERT INTO settings(key, value, updated_at_ms) \
         SELECT ?1, ?2, ?3 WHERE ?4 IS NULL OR EXISTS (SELECT 1 FROM settings WHERE key = ?1) \
         ON CONFLICT (key) DO UPDATE SET value = excluded.value, updated_at_ms = excluded.updated_at_ms \
         WHERE settings.value = ?4",
    )
    .bind(key)
    .bind(value)
    .bind(now_ms)
    .bind(expected)
    .execute(&mut *tx)
    .await?;
    let applied = result.rows_affected() == 1;
    if applied {
        rearm_after_fork_replacement_sqlite(&mut tx, key, previous.as_ref(), value, now_ms).await?;
    }
    sql::commit(tx).await?;
    Ok(applied)
}
