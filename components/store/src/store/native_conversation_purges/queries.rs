//! Transactional reference checking, `'purging'` claim admission, and state
//! transitions for `native_conversation_purges` on PostgreSQL and SQLite.

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};
use sqlx::{Postgres, Sqlite, Transaction};

use super::children::{Moved, Target, names_child};
use super::{
    DEFERRED_RECHECK_MS, NativeConversationPurgeClaim, NativeConversationPurgeCount,
    NativeConversationPurgeRecord, NativeConversationReferenceState, PurgeTuple,
    fork_destination_id, fork_setting_references_native_id, fork_source_session_id,
    tuple_to_record, uuid_advisory_lock_key,
};
use crate::store::session_marks::STATE_MARK;
use crate::store::transcripts::Within;
use crate::store::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::transcript_anchors::{BACKFILL_SENTINEL, SUBAGENT_PREFIX};

fn deferred_detail(state: NativeConversationReferenceState) -> &'static str {
    match state {
        NativeConversationReferenceState::RetainedByLiveSession => {
            "referenced by surviving session, subagent, or staging/pending fork"
        }
        NativeConversationReferenceState::ActiveManagedCall => {
            "source session still pinned by active managed call"
        }
        NativeConversationReferenceState::PinnedByUninstall => {
            "machine provider still pinned by unfinished plugin uninstall"
        }
        NativeConversationReferenceState::KeptForSession => {
            "its session still exists and was not cleared"
        }
        NativeConversationReferenceState::BindingMoved => {
            "the binding of a session in its scope has left the main Store"
        }
        NativeConversationReferenceState::Unreferenced => "",
    }
}

/// Resolve EVERY surviving session scope (`(machine_id, provider, provider_account_id)`)
/// referenced by a `session_fork:<dest>` setting (both destination and source).
/// Shared between reference checking and fork-setting writers so both fence and
/// retain the exact same set of scopes.
pub(super) async fn resolve_fork_scopes_pg(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    value: &serde_json::Value,
) -> Result<std::collections::BTreeSet<(String, String, String)>> {
    let mut scopes = std::collections::BTreeSet::new();
    for (candidate, number) in [
        (fork_destination_id(key), 1i32),
        (
            fork_source_session_id(value),
            value
                .get("source_agent_no")
                .and_then(serde_json::Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(1),
        ),
    ] {
        let Some(candidate) = candidate else {
            continue;
        };
        if let Some(scope) = sql::query_as::<_, (String, String, String)>(
            "SELECT s.machine_id, a.provider, a.provider_account_id FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE s.id = $1 AND a.agent_no=$2",
        )
        .bind(candidate)
        .bind(number)
        .fetch_optional(&mut **tx)
        .await
        .context("resolve PG fork setting scope")?
        {
            scopes.insert(scope);
        }
    }
    Ok(scopes)
}

pub(super) async fn resolve_fork_scopes_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &serde_json::Value,
) -> Result<std::collections::BTreeSet<(String, String, String)>> {
    let mut scopes = std::collections::BTreeSet::new();
    for (candidate, number) in [
        (fork_destination_id(key), 1i32),
        (
            fork_source_session_id(value),
            value
                .get("source_agent_no")
                .and_then(serde_json::Value::as_i64)
                .and_then(|n| i32::try_from(n).ok())
                .unwrap_or(1),
        ),
    ] {
        let Some(candidate) = candidate else {
            continue;
        };
        if let Some(scope) = sql::query_as::<_, (String, String, String)>(
            "SELECT s.machine_id, a.provider, a.provider_account_id FROM sessions s JOIN session_agents a ON a.session_id=s.id WHERE s.id = ?1 AND a.agent_no=?2",
        )
        .bind(candidate)
        .bind(number)
        .fetch_optional(&mut **tx)
        .await
        .context("resolve SQLite fork setting scope")?
        {
            scopes.insert(scope);
        }
    }
    Ok(scopes)
}

async fn fork_scope_retains_pg(
    tx: &mut Transaction<'_, Postgres>,
    key: &str,
    value: &serde_json::Value,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
) -> Result<bool> {
    let scopes = resolve_fork_scopes_pg(tx, key, value).await?;
    Ok(scopes.is_empty()
        || scopes
            .iter()
            .any(|(m, p, a)| m == machine_id && p == provider_id && a == account_id))
}

async fn fork_scope_retains_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    key: &str,
    value: &serde_json::Value,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
) -> Result<bool> {
    let scopes = resolve_fork_scopes_sqlite(tx, key, value).await?;
    Ok(scopes.is_empty()
        || scopes
            .iter()
            .any(|(m, p, a)| m == machine_id && p == provider_id && a == account_id))
}

/// The sessions of a scope that name the conversation, and those whose rows
/// have to tell. A moved session keeps its old anchors here, so the caller
/// skips them.
const NAMING: &str = "SELECT id, known, anchored FROM ( \
       SELECT DISTINCT s.id AS id, \
         COALESCE(a.agent_session_id = $4, FALSE) \
           OR EXISTS (SELECT 1 FROM subagent_events se WHERE se.session_id = s.id AND se.child_id = $4) AS known, \
         EXISTS (SELECT 1 FROM transcript_anchors ta WHERE ta.session_id = s.id AND ta.anchor_key = $5) AS anchored, \
         EXISTS (SELECT 1 FROM transcript_anchors td WHERE td.session_id = s.id AND td.anchor_key = $6) AS scanned \
       FROM sessions s JOIN session_agents a ON a.session_id = s.id \
       WHERE s.machine_id = $1 AND a.provider = $2 AND a.provider_account_id = $3 \
     ) AS scope WHERE known OR anchored OR NOT scanned";

macro_rules! session_names {
    ($name:ident, $db:ty) => {
        async fn $name(
            tx: &mut Transaction<'_, $db>,
            target: &Target,
            moved: &Moved,
        ) -> Result<bool> {
            if moved.named {
                return Ok(true);
            }
            let child = &target.conversation;
            let mut sessions: Vec<(String, bool, bool)> = sql::query_as(NAMING)
                .bind(&target.machine)
                .bind(&target.provider)
                .bind(&target.account)
                .bind(child)
                .bind(format!("{SUBAGENT_PREFIX}{child}"))
                .bind(BACKFILL_SENTINEL)
                .fetch_all(&mut **tx)
                .await
                .context("check surviving native conversation references")?;
            if sessions.iter().any(|(_, known, _)| *known) {
                return Ok(true);
            }
            sessions.retain(|(id, _, _)| !moved.sessions.contains(id));
            if sessions.iter().any(|(_, _, anchored)| *anchored) {
                return Ok(true);
            }
            for (id, _, _) in &sessions {
                let named = match Store::transcript_in(&mut **tx, id).await? {
                    Within::Here(mut rows) => names_child(&mut rows, child).await?,
                    // It moved just now, so nobody has asked it.
                    Within::Moved => true,
                };
                if named {
                    return Ok(true);
                }
            }
            Ok(false)
        }
    };
}
session_names!(session_names_pg, Postgres);
session_names!(session_names_sqlite, Sqlite);

/// Whether a session still keeps the conversation, although it may have replaced
/// it: the source session until its owner cleared it, in the Trash even then,
/// and any other session that has not cleared it. Only the hard delete removes
/// these rows.
macro_rules! kept {
    ($deleted:literal, $source:literal, $conversation:literal) => {
        concat!(
            "(EXISTS (SELECT 1 FROM sessions s \
               LEFT JOIN session_native_conversations r \
                 ON r.session_id = s.id AND r.native_conversation_id = ",
            $conversation,
            " WHERE s.id = ",
            $source,
            " AND (r.cleared_at_ms IS NULL \
                 OR s.trashed_at_ms IS NOT NULL OR s.",
            $deleted,
            " IS NOT NULL)) \
             OR EXISTS (SELECT 1 FROM session_native_conversations r \
               WHERE r.native_conversation_id = ",
            $conversation,
            " AND r.session_id <> ",
            $source,
            " AND r.cleared_at_ms IS NULL))"
        )
    };
}

macro_rules! session_keeps {
    ($name:ident, $count:ident, $db:ty, $deleted:literal) => {
        async fn $name(
            tx: &mut Transaction<'_, $db>,
            source_session_id: &str,
            native_conversation_id: &str,
        ) -> Result<bool> {
            sql::query_scalar(concat!("SELECT ", kept!($deleted, "$1", "$2")))
                .bind(source_session_id)
                .bind(native_conversation_id)
                .fetch_one(&mut **tx)
                .await
                .context("check the sessions that keep a native conversation")
        }

        pub(super) async fn $count(
            pool: &sqlx::Pool<$db>,
        ) -> Result<Vec<NativeConversationPurgeCount>> {
            sql::query_as(concat!(
                "SELECT machine_id, provider_id, state, class, COUNT(*) AS conversations \
                 FROM (SELECT machine_id, provider_id, state, CASE WHEN ",
                kept!($deleted, "p.source_session_id", "p.native_conversation_id"),
                " THEN 'kept' ELSE 'releasable' END AS class \
                   FROM native_conversation_purges p) AS judged \
                 GROUP BY machine_id, provider_id, state, class \
                 ORDER BY machine_id, provider_id, state, class"
            ))
            .fetch_all(pool)
            .await
            .context("count native conversation purges")
        }
    };
}
session_keeps!(session_keeps_pg, count_by_class_pg, Postgres, "deleted_at");
session_keeps!(
    session_keeps_sqlite,
    count_by_class_sqlite,
    Sqlite,
    "deleted_at_ms"
);

/// Whether the ledger has, or may have, the binding of a session that could use a
/// conversation of this scope: a new native ID is then not in the main Store. A
/// mark without a session counts, because its scope is unknown.
///
/// A move of a binding looks for claims of its scope behind its own mark. Both are
/// rows of one database, so either the claim sees the mark or the move the claim.
async fn binding_moved_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    target: &Target,
    source_session_id: &str,
) -> Result<bool> {
    sql::query_scalar(
        "SELECT EXISTS (SELECT 1 FROM settings mark \
           LEFT JOIN sessions s ON s.id = substr(mark.key, length($1) + 1) \
         WHERE mark.key >= $1 AND mark.key < $1 || char(1114111) \
           AND (s.id IS NULL OR s.id = $2 OR (s.machine_id = $3 \
             AND ((s.provider = $4 AND s.provider_account_id = $5) \
               OR EXISTS (SELECT 1 FROM session_agents a WHERE a.session_id = s.id \
                    AND a.provider = $4 AND a.provider_account_id = $5)))))",
    )
    .bind(STATE_MARK)
    .bind(source_session_id)
    .bind(&target.machine)
    .bind(&target.provider)
    .bind(&target.account)
    .fetch_one(&mut **tx)
    .await
    .context("check the bindings that have left the main Store")
}

const HOLD_CLAIM: &str = "UPDATE native_conversation_purges \
     SET next_attempt_at_ms = $2, last_detail = $3, updated_at_ms = $4 \
     WHERE operation_id = $1 AND state = 'purging'";

/// A claim from before the rule whose conversation a session still keeps. The
/// Machine may know an earlier attempt, so the row stays `purging` and new
/// references stay out, but the Machine is not asked again.
async fn hold_claim_pg(
    tx: &mut Transaction<'_, Postgres>,
    record: &NativeConversationPurgeRecord,
    state: NativeConversationReferenceState,
    now_ms: i64,
) -> Result<()> {
    sql::query(HOLD_CLAIM)
        .bind(&record.operation_id)
        .bind(now_ms.saturating_add(DEFERRED_RECHECK_MS))
        .bind(deferred_detail(state))
        .bind(now_ms)
        .execute(&mut **tx)
        .await
        .context("hold a native purge claim")?;
    Ok(())
}

/// The same on SQLite.
async fn hold_claim_sqlite(
    tx: &mut Transaction<'_, Sqlite>,
    record: &NativeConversationPurgeRecord,
    state: NativeConversationReferenceState,
    now_ms: i64,
) -> Result<()> {
    sql::query(HOLD_CLAIM)
        .bind(&record.operation_id)
        .bind(now_ms.saturating_add(DEFERRED_RECHECK_MS))
        .bind(deferred_detail(state))
        .bind(now_ms)
        .execute(&mut **tx)
        .await
        .context("hold a native purge claim")?;
    Ok(())
}

pub(in crate::store) async fn check_references_pg_tx(
    tx: &mut Transaction<'_, Postgres>,
    machine_id: &str,
    provider_id: &str,
    account_id: &str,
    source_session_id: &str,
    native_conversation_id: &str,
) -> Result<NativeConversationReferenceState> {
    let target = Target {
        machine: machine_id.to_owned(),
        provider: provider_id.to_owned(),
        account: account_id.to_owned(),
        conversation: native_conversation_id.to_owned(),
    };
    if session_names_pg(tx, &target, &Moved::default()).await? {
        return Ok(NativeConversationReferenceState::RetainedByLiveSession);
    }

    let fork_rows: Vec<(String, serde_json::Value)> =
        sql::query_as("SELECT key, value FROM settings WHERE key LIKE 'session_fork:%'")
            .fetch_all(&mut **tx)
            .await
            .context("check PG staging/pending fork references")?;
    for (key, value) in &fork_rows {
        if fork_setting_references_native_id(value, native_conversation_id)
            && fork_scope_retains_pg(tx, key, value, machine_id, provider_id, account_id).await?
        {
            return Ok(NativeConversationReferenceState::RetainedByLiveSession);
        }
    }

    if session_keeps_pg(tx, source_session_id, native_conversation_id).await? {
        return Ok(NativeConversationReferenceState::KeptForSession);
    }

    let active_call: bool = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM managed_agent_calls \
           WHERE (parent_session_id = $1 OR child_session_id = $1) \
             AND state NOT IN ('completed', 'failed', 'cancelled') \
         )",
    )
    .bind(source_session_id)
    .fetch_one(&mut **tx)
    .await
    .context("check PG active managed call references")?;
    if active_call {
        return Ok(NativeConversationReferenceState::ActiveManagedCall);
    }

    let active_uninstall: bool = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM plugin_uninstall_operations \
           WHERE machine_id = $1 AND plugin_id = $2 \
             AND phase NOT IN ('completed', 'compensated', 'aborted') \
         )",
    )
    .bind(machine_id)
    .bind(provider_id)
    .fetch_one(&mut **tx)
    .await
    .context("check PG unfinished plugin uninstall operations")?;
    if active_uninstall {
        return Ok(NativeConversationReferenceState::PinnedByUninstall);
    }
    Ok(NativeConversationReferenceState::Unreferenced)
}

pub(super) async fn check_references_sqlite_tx(
    tx: &mut Transaction<'_, Sqlite>,
    target: &Target,
    source_session_id: &str,
    moved: &Moved,
) -> Result<NativeConversationReferenceState> {
    let Target {
        machine: machine_id,
        provider: provider_id,
        account: account_id,
        conversation: native_conversation_id,
    } = target;
    if binding_moved_sqlite(tx, target, source_session_id).await? {
        return Ok(NativeConversationReferenceState::BindingMoved);
    }
    if session_names_sqlite(tx, target, moved).await? {
        return Ok(NativeConversationReferenceState::RetainedByLiveSession);
    }

    let fork_rows: Vec<(String, serde_json::Value)> =
        sql::query_as("SELECT key, value FROM settings WHERE key LIKE 'session_fork:%'")
            .fetch_all(&mut **tx)
            .await
            .context("check SQLite staging/pending fork references")?;
    for (key, value) in &fork_rows {
        if fork_setting_references_native_id(value, native_conversation_id)
            && fork_scope_retains_sqlite(tx, key, value, machine_id, provider_id, account_id)
                .await?
        {
            return Ok(NativeConversationReferenceState::RetainedByLiveSession);
        }
    }

    if session_keeps_sqlite(tx, source_session_id, native_conversation_id).await? {
        return Ok(NativeConversationReferenceState::KeptForSession);
    }

    let active_call: i64 = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM managed_agent_calls \
           WHERE (parent_session_id = ?1 OR child_session_id = ?1) \
             AND state NOT IN ('completed', 'failed', 'cancelled') \
         )",
    )
    .bind(source_session_id)
    .fetch_one(&mut **tx)
    .await
    .context("check SQLite active managed call references")?;
    // The old rows of moved calls do not end any more.
    if moved.called.unwrap_or(active_call != 0) {
        return Ok(NativeConversationReferenceState::ActiveManagedCall);
    }

    let active_uninstall: i64 = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM plugin_uninstall_operations \
           WHERE machine_id = ?1 AND plugin_id = ?2 \
             AND phase NOT IN ('completed', 'compensated', 'aborted') \
         )",
    )
    .bind(machine_id)
    .bind(provider_id)
    .fetch_one(&mut **tx)
    .await
    .context("check SQLite unfinished plugin uninstall operations")?;
    if active_uninstall != 0 {
        return Ok(NativeConversationReferenceState::PinnedByUninstall);
    }
    Ok(NativeConversationReferenceState::Unreferenced)
}

#[allow(clippy::too_many_lines)]
pub(super) async fn claim_pg(
    pg: &PostgresStorage,
    operation_id: &str,
    now_ms: i64,
    lease_ms: i64,
) -> Result<NativeConversationPurgeClaim> {
    let mut tx = sql::begin(&pg.pool).await?;
    let row: Option<PurgeTuple> = sql::query_as(
        "SELECT operation_id, machine_id, provider_id, account_id, source_session_id, \
                native_conversation_id, state, attempts, last_detail, \
                next_attempt_at_ms, created_at_ms, updated_at_ms \
         FROM native_conversation_purges WHERE operation_id = $1 FOR UPDATE",
    )
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .with_context(|| format!("lock PG native purge {operation_id}"))?;
    let Some(row) = row else {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    };
    let mut record = tuple_to_record(row);
    if record.state == "completed" || record.next_attempt_at_ms > now_ms {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    }
    sql::query("SELECT pg_advisory_xact_lock($1)")
        .bind(uuid_advisory_lock_key(&record.native_conversation_id))
        .execute(&mut *tx)
        .await
        .context("acquire PG native purge advisory lock")?;

    let lease_until = now_ms.saturating_add(lease_ms);
    let next_attempt = record
        .attempts
        .checked_add(1)
        .context("PG native purge attempt counter overflow")?;
    if record.state == "purging" {
        let conversation = &record.native_conversation_id;
        if session_keeps_pg(&mut tx, &record.source_session_id, conversation).await? {
            let state = NativeConversationReferenceState::KeptForSession;
            hold_claim_pg(&mut tx, &record, state, now_ms).await?;
            sql::commit(tx).await?;
            return Ok(NativeConversationPurgeClaim::Deferred {
                state,
                detail: deferred_detail(state).to_owned(),
            });
        }
        sql::query(
            "UPDATE native_conversation_purges \
             SET attempts = $2, next_attempt_at_ms = $3, updated_at_ms = $4 \
             WHERE operation_id = $1 AND state = 'purging'",
        )
        .bind(operation_id)
        .bind(next_attempt)
        .bind(lease_until)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .context("extend PG native purge claim lease")?;
        sql::commit(tx).await?;
        record.attempts = next_attempt;
        record.next_attempt_at_ms = lease_until;
        record.updated_at_ms = now_ms;
        return Ok(NativeConversationPurgeClaim::Claimed {
            record,
            recovered: true,
        });
    }

    let other_purging: bool = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM native_conversation_purges \
           WHERE machine_id = $1 AND provider_id = $2 AND account_id = $3 \
             AND native_conversation_id = $4 AND state = 'purging' AND operation_id <> $5 \
         )",
    )
    .bind(&record.machine_id)
    .bind(&record.provider_id)
    .bind(&record.account_id)
    .bind(&record.native_conversation_id)
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .context("check PG concurrent purging claim")?;
    if other_purging {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    }

    let ref_state = check_references_pg_tx(
        &mut tx,
        &record.machine_id,
        &record.provider_id,
        &record.account_id,
        &record.source_session_id,
        &record.native_conversation_id,
    )
    .await?;
    if ref_state != NativeConversationReferenceState::Unreferenced {
        let detail = deferred_detail(ref_state);
        let next = now_ms.saturating_add(DEFERRED_RECHECK_MS);
        sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = $2, last_detail = $3, updated_at_ms = $4 \
             WHERE operation_id = $1 AND state IN ('pending', 'deferred')",
        )
        .bind(operation_id)
        .bind(next)
        .bind(detail)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .context("defer PG native purge")?;
        sql::commit(tx).await?;
        return Ok(NativeConversationPurgeClaim::Deferred {
            state: ref_state,
            detail: detail.to_owned(),
        });
    }

    sql::query(
        "UPDATE native_conversation_purges \
         SET state = 'purging', attempts = $2, next_attempt_at_ms = $3, updated_at_ms = $4 \
         WHERE operation_id = $1 AND state IN ('pending', 'deferred')",
    )
    .bind(operation_id)
    .bind(next_attempt)
    .bind(lease_until)
    .bind(now_ms)
    .execute(&mut *tx)
    .await
    .context("claim PG native purge")?;
    sql::commit(tx).await?;
    "purging".clone_into(&mut record.state);
    record.attempts = next_attempt;
    record.next_attempt_at_ms = lease_until;
    record.updated_at_ms = now_ms;
    Ok(NativeConversationPurgeClaim::Claimed {
        record,
        recovered: false,
    })
}

const UNREADABLE: &str = "a transcript that may reference it cannot be read";

/// [`claim_sqlite`], with the sessions that its transaction cannot read. They are
/// asked before it, and again when the claim keeps new references out: only then
/// is it handed over.
pub(super) async fn claim_with_ledger(
    store: &Store,
    db: &SqliteStorage,
    operation_id: &str,
    now_ms: i64,
    lease_ms: i64,
) -> Result<NativeConversationPurgeClaim> {
    let target: Option<Target> = sql::query_as(
        "SELECT machine_id AS machine, provider_id AS provider, account_id AS account, \
                native_conversation_id AS conversation \
         FROM native_conversation_purges WHERE operation_id = $1",
    )
    .bind(operation_id)
    .fetch_optional(&db.pool)
    .await
    .with_context(|| format!("read native purge target {operation_id}"))?;
    let Some(target) = target else {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    };
    let source: String = sql::query_scalar(
        "SELECT source_session_id FROM native_conversation_purges WHERE operation_id = $1",
    )
    .bind(operation_id)
    .fetch_one(&db.pool)
    .await
    .with_context(|| format!("read native purge source {operation_id}"))?;
    let ask = async || match store.moved_references(&target, &source).await {
        Ok(moved) => Some(moved),
        Err(error) => {
            tracing::warn!(
                operation = operation_id,
                error = %format_args!("{error:#}"),
                "a native conversation is kept: a transcript cannot be read"
            );
            None
        }
    };
    let before = ask().await;
    let claim = claim_sqlite(db, operation_id, now_ms, lease_ms, &target, before.as_ref()).await?;
    let NativeConversationPurgeClaim::Claimed { record, recovered } = &claim else {
        return Ok(claim);
    };
    #[cfg(any(test, feature = "test-support"))]
    crate::store::fixtures::SqliteWriteLatch::pause("native_conversation_purges::committed").await;
    let mut state = NativeConversationReferenceState::RetainedByLiveSession;
    let detail = match ask().await {
        Some(moved) if moved.named => deferred_detail(state),
        Some(moved) if moved.called == Some(true) => {
            state = NativeConversationReferenceState::ActiveManagedCall;
            deferred_detail(state)
        }
        Some(_) => return Ok(claim),
        None => UNREADABLE,
    };
    // An earlier attempt may have reached the Machine, so its claim stays and is
    // tried again after the lease.
    if !recovered {
        let next = now_ms.saturating_add(DEFERRED_RECHECK_MS);
        let attempts = Some(record.attempts);
        defer_entry(store, operation_id, attempts, next, Some(detail), now_ms).await?;
    }
    Ok(NativeConversationPurgeClaim::Deferred {
        state,
        detail: detail.to_owned(),
    })
}

#[allow(clippy::too_many_lines)]
async fn claim_sqlite(
    db: &SqliteStorage,
    operation_id: &str,
    now_ms: i64,
    lease_ms: i64,
    target: &Target,
    moved: Option<&Moved>,
) -> Result<NativeConversationPurgeClaim> {
    let mut tx = sql::immediate(&db.pool, "native_conversation_purges::claim_sqlite").await?;
    let row: Option<PurgeTuple> = sql::query_as(
        "SELECT operation_id, machine_id, provider_id, account_id, source_session_id, \
                native_conversation_id, state, attempts, last_detail, \
                next_attempt_at_ms, created_at_ms, updated_at_ms \
         FROM native_conversation_purges WHERE operation_id = ?1",
    )
    .bind(operation_id)
    .fetch_optional(&mut *tx)
    .await
    .with_context(|| format!("read SQLite native purge {operation_id}"))?;
    let Some(row) = row else {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    };
    let mut record = tuple_to_record(row);
    if record.state == "completed" || record.next_attempt_at_ms > now_ms {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    }

    let lease_until = now_ms.saturating_add(lease_ms);
    let next_attempt = record
        .attempts
        .checked_add(1)
        .context("SQLite native purge attempt counter overflow")?;
    if record.state == "purging" {
        let source = &record.source_session_id;
        let held = if binding_moved_sqlite(&mut tx, target, source).await? {
            Some(NativeConversationReferenceState::BindingMoved)
        } else if session_keeps_sqlite(&mut tx, source, &record.native_conversation_id).await? {
            Some(NativeConversationReferenceState::KeptForSession)
        } else {
            None
        };
        if let Some(state) = held {
            hold_claim_sqlite(&mut tx, &record, state, now_ms).await?;
            sql::commit(tx).await?;
            return Ok(NativeConversationPurgeClaim::Deferred {
                state,
                detail: deferred_detail(state).to_owned(),
            });
        }
        sql::query(
            "UPDATE native_conversation_purges \
             SET attempts = ?2, next_attempt_at_ms = ?3, updated_at_ms = ?4 \
             WHERE operation_id = ?1 AND state = 'purging'",
        )
        .bind(operation_id)
        .bind(next_attempt)
        .bind(lease_until)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .context("extend SQLite native purge claim lease")?;
        sql::commit(tx).await?;
        record.attempts = next_attempt;
        record.next_attempt_at_ms = lease_until;
        record.updated_at_ms = now_ms;
        return Ok(NativeConversationPurgeClaim::Claimed {
            record,
            recovered: true,
        });
    }

    let other_purging: i64 = sql::query_scalar(
        "SELECT EXISTS ( \
           SELECT 1 FROM native_conversation_purges \
           WHERE machine_id = ?1 AND provider_id = ?2 AND account_id = ?3 \
             AND native_conversation_id = ?4 AND state = 'purging' AND operation_id <> ?5 \
         )",
    )
    .bind(&record.machine_id)
    .bind(&record.provider_id)
    .bind(&record.account_id)
    .bind(&record.native_conversation_id)
    .bind(operation_id)
    .fetch_one(&mut *tx)
    .await
    .context("check SQLite concurrent purging claim")?;
    if other_purging != 0 {
        return Ok(NativeConversationPurgeClaim::AlreadyClaimedOrSettled);
    }

    let (ref_state, detail) = if let Some(moved) = moved {
        let source = &record.source_session_id;
        let state = check_references_sqlite_tx(&mut tx, target, source, moved).await?;
        (state, deferred_detail(state))
    } else {
        let state = NativeConversationReferenceState::RetainedByLiveSession;
        (state, UNREADABLE)
    };
    if ref_state != NativeConversationReferenceState::Unreferenced {
        let next = now_ms.saturating_add(DEFERRED_RECHECK_MS);
        sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = ?2, last_detail = ?3, updated_at_ms = ?4 \
             WHERE operation_id = ?1 AND state IN ('pending', 'deferred')",
        )
        .bind(operation_id)
        .bind(next)
        .bind(detail)
        .bind(now_ms)
        .execute(&mut *tx)
        .await
        .context("defer SQLite native purge")?;
        sql::commit(tx).await?;
        return Ok(NativeConversationPurgeClaim::Deferred {
            state: ref_state,
            detail: detail.to_owned(),
        });
    }

    sql::query(
        "UPDATE native_conversation_purges \
         SET state = 'purging', attempts = ?2, next_attempt_at_ms = ?3, updated_at_ms = ?4 \
         WHERE operation_id = ?1 AND state IN ('pending', 'deferred')",
    )
    .bind(operation_id)
    .bind(next_attempt)
    .bind(lease_until)
    .bind(now_ms)
    .execute(&mut *tx)
    .await
    .context("claim SQLite native purge")?;
    sql::commit(tx).await?;
    "purging".clone_into(&mut record.state);
    record.attempts = next_attempt;
    record.next_attempt_at_ms = lease_until;
    record.updated_at_ms = now_ms;
    Ok(NativeConversationPurgeClaim::Claimed {
        record,
        recovered: false,
    })
}

pub(super) async fn settle_completed(
    store: &Store,
    operation_id: &str,
    expected_attempts: i32,
    detail: Option<&str>,
    now_ms: i64,
) -> Result<bool> {
    let rows = match &store.backend {
        StorageBackend::Postgres(pg) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'completed', last_detail = $3, updated_at_ms = $4 \
             WHERE operation_id = $1 AND state = 'purging' AND attempts = $2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(detail)
        .bind(now_ms)
        .execute(&pg.pool)
        .await
        .with_context(|| format!("settle PG native purge {operation_id}"))?
        .rows_affected(),
        StorageBackend::Sqlite(db) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'completed', last_detail = ?3, updated_at_ms = ?4 \
             WHERE operation_id = ?1 AND state = 'purging' AND attempts = ?2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(detail)
        .bind(now_ms)
        .execute(&db.pool)
        .await
        .with_context(|| format!("settle SQLite native purge {operation_id}"))?
        .rows_affected(),
    };
    Ok(rows == 1)
}

pub(super) async fn defer_entry(
    store: &Store,
    operation_id: &str,
    purging_expected_attempts: Option<i32>,
    next_attempt_at_ms: i64,
    detail: Option<&str>,
    now_ms: i64,
) -> Result<bool> {
    let rows = match (&store.backend, purging_expected_attempts) {
        (StorageBackend::Postgres(pg), Some(expected_attempts)) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = $3, last_detail = $4, updated_at_ms = $5 \
             WHERE operation_id = $1 AND state = 'purging' AND attempts = $2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&pg.pool)
        .await
        .with_context(|| format!("release PG undispatched native purge {operation_id}"))?
        .rows_affected(),
        (StorageBackend::Postgres(pg), None) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = $2, last_detail = $3, updated_at_ms = $4 \
             WHERE operation_id = $1 AND state IN ('pending', 'deferred')",
        )
        .bind(operation_id)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&pg.pool)
        .await
        .with_context(|| format!("defer PG native purge {operation_id}"))?
        .rows_affected(),
        (StorageBackend::Sqlite(db), Some(expected_attempts)) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = ?3, last_detail = ?4, updated_at_ms = ?5 \
             WHERE operation_id = ?1 AND state = 'purging' AND attempts = ?2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&db.pool)
        .await
        .with_context(|| format!("release SQLite undispatched native purge {operation_id}"))?
        .rows_affected(),
        (StorageBackend::Sqlite(db), None) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'deferred', next_attempt_at_ms = ?2, last_detail = ?3, updated_at_ms = ?4 \
             WHERE operation_id = ?1 AND state IN ('pending', 'deferred')",
        )
        .bind(operation_id)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&db.pool)
        .await
        .with_context(|| format!("defer SQLite native purge {operation_id}"))?
        .rows_affected(),
    };
    Ok(rows == 1)
}

pub(super) async fn release_claim_to_pending(
    store: &Store,
    operation_id: &str,
    expected_attempts: i32,
    next_attempt_at_ms: i64,
    detail: Option<&str>,
    now_ms: i64,
) -> Result<bool> {
    let rows = match &store.backend {
        StorageBackend::Postgres(pg) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'pending', next_attempt_at_ms = $3, \
                 last_detail = $4, updated_at_ms = $5 \
             WHERE operation_id = $1 AND state = 'purging' AND attempts = $2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&pg.pool)
        .await
        .with_context(|| format!("release PG native purge claim {operation_id}"))?
        .rows_affected(),
        StorageBackend::Sqlite(db) => sql::query(
            "UPDATE native_conversation_purges \
             SET state = 'pending', next_attempt_at_ms = ?3, \
                 last_detail = ?4, updated_at_ms = ?5 \
             WHERE operation_id = ?1 AND state = 'purging' AND attempts = ?2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&db.pool)
        .await
        .with_context(|| format!("release SQLite native purge claim {operation_id}"))?
        .rows_affected(),
    };
    Ok(rows == 1)
}

pub(super) async fn keep_claim_with_backoff(
    store: &Store,
    operation_id: &str,
    expected_attempts: i32,
    next_attempt_at_ms: i64,
    detail: Option<&str>,
    now_ms: i64,
) -> Result<bool> {
    let rows = match &store.backend {
        StorageBackend::Postgres(pg) => sql::query(
            "UPDATE native_conversation_purges \
             SET next_attempt_at_ms = $3, \
                 last_detail = $4, updated_at_ms = $5 \
             WHERE operation_id = $1 AND state = 'purging' AND attempts = $2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&pg.pool)
        .await
        .with_context(|| format!("keep PG native purge claim {operation_id}"))?
        .rows_affected(),
        StorageBackend::Sqlite(db) => sql::query(
            "UPDATE native_conversation_purges \
             SET next_attempt_at_ms = ?3, \
                 last_detail = ?4, updated_at_ms = ?5 \
             WHERE operation_id = ?1 AND state = 'purging' AND attempts = ?2",
        )
        .bind(operation_id)
        .bind(expected_attempts)
        .bind(next_attempt_at_ms)
        .bind(detail)
        .bind(now_ms)
        .execute(&db.pool)
        .await
        .with_context(|| format!("keep SQLite native purge claim {operation_id}"))?
        .rows_affected(),
    };
    Ok(rows == 1)
}

pub(super) async fn reschedule_pending(
    store: &Store,
    operation_id: &str,
    next_attempt_at_ms: i64,
    detail: Option<&str>,
    now_ms: i64,
) -> Result<()> {
    match &store.backend {
        StorageBackend::Postgres(pg) => {
            sql::query(
                "UPDATE native_conversation_purges \
                 SET attempts = attempts + 1, next_attempt_at_ms = $2, \
                     last_detail = $3, updated_at_ms = $4 \
                 WHERE operation_id = $1 AND state = 'pending'",
            )
            .bind(operation_id)
            .bind(next_attempt_at_ms)
            .bind(detail)
            .bind(now_ms)
            .execute(&pg.pool)
            .await
            .with_context(|| format!("reschedule PG native purge {operation_id}"))?;
        }
        StorageBackend::Sqlite(db) => {
            sql::query(
                "UPDATE native_conversation_purges \
                 SET attempts = attempts + 1, next_attempt_at_ms = ?2, \
                     last_detail = ?3, updated_at_ms = ?4 \
                 WHERE operation_id = ?1 AND state = 'pending'",
            )
            .bind(operation_id)
            .bind(next_attempt_at_ms)
            .bind(detail)
            .bind(now_ms)
            .execute(&db.pool)
            .await
            .with_context(|| format!("reschedule SQLite native purge {operation_id}"))?;
        }
    }
    Ok(())
}
