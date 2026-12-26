//! One session as the main Store has it, for the move to its actor
//! ([`crate::session_import`]). Only [`give_back`] writes.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};
use serde_json::Value;
use sqlx::{Column as _, Row as _, SqliteConnection, TypeInfo as _, ValueRef as _};

use super::{
    SqliteStorage, StorageBackend, Store,
    session_work::{MOVED, MovedWork, work_here},
    sql,
};
use crate::delivery_origin::DeliveryOrigin;
use crate::model::QueuedMessage;

mod details;
#[cfg(any(test, feature = "test-support"))]
mod fixtures;
pub mod give_back;
#[cfg(any(test, feature = "test-support"))]
pub mod rehearsal;

/// The Providers whose sessions may move to an actor. A session counts with every
/// Provider that it ever used. This list is not that of the transcripts, which
/// move earlier: a Provider there says nothing about its prompts.
pub const PROVIDERS: &[&str] = &["codex"];

/// Why a session stays where it is.
#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Refusal {
    NoSession,
    Deleted,
    /// It is in the Trash, and its deletion was asked for.
    WaitingDeletion,
    /// A session of Matrix itself.
    System,
    /// It uses, or used, a Provider that may not move.
    Provider,
    /// Its transcript is not in the ledger, or is being cleared or restored.
    Transcript,
    /// A move to or from the Trash holds it.
    Reserved,
    AgentAdvance,
    Duplicate,
    ProviderTransition,
    AutomationRun,
    WorktreeDeletion,
    /// Work that is open, by its kind.
    Work(String),
    DraftTransfer,
    /// A completion notice waits among its prompts.
    Notice,
    /// A prompt may be on its way.
    PromptInFlight,
    Steer,
    DeliveryHold,
    CancelledPrompt,
    UndeliveredNotice,
    ProviderReload,
    StartupCleanup,
    OutputPaused,
    Delegation,
    ForkStaging,
    ContextDelivery,
    /// Its first message waits for a new agent.
    WaitsForAgent,
    UnknownSetting(String),
    /// A setting with a value that this release does not know.
    SettingValue(&'static str),
    /// Rows, columns or records that this release cannot read.
    Unreadable(&'static str),
    /// Another move of the session has not ended, or its actor has it.
    Marked,
    /// The Hub knows something that forbids it.
    Hub(&'static str),
}

impl Refusal {
    /// The reason without anything that belongs to one session.
    #[must_use]
    pub const fn name(&self) -> &'static str {
        match self {
            Self::NoSession => "no_session",
            Self::Deleted => "deleted",
            Self::WaitingDeletion => "waiting_deletion",
            Self::System => "system",
            Self::Provider => "provider",
            Self::Transcript => "transcript",
            Self::Reserved => "reserved",
            Self::AgentAdvance => "agent_advance",
            Self::Duplicate => "duplicate",
            Self::ProviderTransition => "provider_transition",
            Self::AutomationRun => "automation_run",
            Self::WorktreeDeletion => "worktree_deletion",
            Self::Work(_) => "work",
            Self::DraftTransfer => "draft_transfer",
            Self::Notice => "notice",
            Self::PromptInFlight => "prompt_in_flight",
            Self::Steer => "steer",
            Self::DeliveryHold => "delivery_hold",
            Self::CancelledPrompt => "cancelled_prompt",
            Self::UndeliveredNotice => "undelivered_notice",
            Self::ProviderReload => "provider_reload",
            Self::StartupCleanup => "startup_cleanup",
            Self::OutputPaused => "output_paused",
            Self::Delegation => "delegation",
            Self::ForkStaging => "fork_staging",
            Self::ContextDelivery => "context_delivery",
            Self::WaitsForAgent => "waits_for_agent",
            Self::UnknownSetting(_) => "unknown_setting",
            Self::SettingValue(_) => "setting_value",
            Self::Unreadable(_) => "unreadable",
            Self::Marked => "marked",
            Self::Hub(reason) => reason,
        }
    }
}

impl std::fmt::Display for Refusal {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let name = self.name();
        match self {
            Self::Work(what) | Self::UnknownSetting(what) => write!(f, "{name}: {what}"),
            Self::SettingValue(what) | Self::Unreadable(what) => write!(f, "{name}: {what}"),
            _ => f.write_str(name),
        }
    }
}

/// What the move does with the rows of a table that name the session.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Rows {
    /// The actor gets them.
    Moves,
    /// The view `session_work` lists those that are open, or the ledger has them
    /// ([`MovedWork`]). One of them refuses the move.
    Work,
    /// One that matches this condition refuses the move.
    Open(Refusal, &'static str),
    /// The main Store goes on keeping them, whoever has the queue.
    Stays,
    /// The column names something else, such as a login.
    Other,
}

/// Every column that may name a session.
pub const TABLES: &[(&str, &str, Rows)] = {
    use Rows::{Moves, Open, Other, Stays, Work};
    const RUN: &str = "state NOT IN ('completed','quiet','needs_attention','failed','cancelled',\
         'skipped','deferred_expired')";
    const ADVANCE: &str = "phase NOT IN ('committed','aborted')";
    &[
        ("active_client_leases", "session_id", Other),
        ("agent_api_operations", "parent_session_id", Stays),
        ("approval_notices", "parent_session_id", Work),
        ("archived_lineage_segments", "source_session_id", Stays),
        ("auth_audit_events", "target_session_id", Other),
        (
            "automation_approval_challenges",
            "browser_session_id",
            Other,
        ),
        ("automation_revisions", "staged_by_session_id", Stays),
        (
            "automation_run_descendants",
            "child_session_id",
            Open(Refusal::AutomationRun, "cleanup_state<>'confirmed'"),
        ),
        (
            "automation_runs",
            "session_id",
            Open(Refusal::AutomationRun, RUN),
        ),
        ("background_command_notices", "parent_session_id", Work),
        ("background_commands", "session_id", Work),
        ("capacity_waiters", "session_id", Other),
        ("draft_document_tombstones", "restore_session_id", Stays),
        ("draft_document_trash_meta", "source_session_id", Stays),
        // The ledger has the transcript already.
        ("events", "session_id", Stays),
        ("experiment_audit_log", "actor_session_id", Stays),
        ("experiment_mcp_call_facts", "session_id", Stays),
        ("experiment_mcp_call_facts", "session_created_at_ms", Other),
        ("experiment_proposals", "proposer_session_id", Stays),
        ("managed_agent_calls", "parent_session_id", Work),
        ("managed_agent_calls", "child_session_id", Work),
        (
            "managed_call_approval_revisions",
            "parent_session_id",
            Stays,
        ),
        ("managed_call_approvals", "parent_session_id", Work),
        ("managed_call_notices", "parent_session_id", Work),
        ("managed_review_inputs", "parent_session_id", Stays),
        ("managed_review_sources", "parent_session_id", Stays),
        ("native_conversation_purges", "source_session_id", Stays),
        ("notification_intents", "session_id", Stays),
        ("p10_admission_records", "session_id", Stays),
        ("peer_notices", "parent_session_id", Work),
        ("peer_watches", "sender", Work),
        ("peer_watches", "target", Work),
        ("prompt_dispatches", "session_id", Moves),
        // Kept for good as the proof that a worker of the account ended. Whether the
        // account lets a prompt leave is asked again for each one.
        ("provider_account_agent_stops", "session_id", Stays),
        ("provider_account_stops", "session_id", Stays),
        (
            "provider_session_transitions",
            "session_id",
            Open(Refusal::ProviderTransition, "NOT finished"),
        ),
        ("provider_usage_events", "session_fingerprint", Other),
        ("provider_usage_events", "session_attribution", Other),
        ("route_receipts", "parent_session_id", Stays),
        ("runtime_incidents", "session_id", Stays),
        ("scheduled_wakeups", "session_id", Moves),
        ("session_active_spec", "session_id", Stays),
        (
            "session_agent_advances",
            "session_id",
            Open(Refusal::AgentAdvance, ADVANCE),
        ),
        ("session_agent_segments", "session_id", Stays),
        ("session_agents", "session_id", Stays),
        ("session_agents", "agent_session_id", Other),
        // Only until its actor has it.
        ("session_births", "session_id", Stays),
        ("session_cache_events", "session_id", Stays),
        ("session_cache_events", "native_session_id", Other),
        ("session_draft_transfers", "session_id", Moves),
        (
            "session_duplicate_receipts",
            "source_session_id",
            Open(Refusal::Duplicate, "state<>'ready'"),
        ),
        (
            "session_duplicate_receipts",
            "destination_session_id",
            Open(Refusal::Duplicate, "state<>'ready'"),
        ),
        ("session_experiment_assignments", "session_id", Stays),
        (
            "session_experiment_assignments",
            "session_created_at_ms",
            Other,
        ),
        ("session_lineage_edges", "child_session_id", Stays),
        ("session_lineage_edges", "parent_session_id", Stays),
        ("session_native_conversations", "session_id", Stays),
        ("session_pinned_docs", "session_id", Stays),
        ("session_policy_intents", "session_id", Stays),
        // Says that an earlier session with this ID was purged.
        ("session_purges", "session_id", Stays),
        (
            "session_reservations",
            "session_id",
            Open(Refusal::Reserved, "TRUE"),
        ),
        ("session_turn_completions", "session_id", Stays),
        ("session_widget_clears", "session_id", Stays),
        ("session_widget_html_stage_begins", "session_id", Stays),
        ("session_widget_html_stage_chunks", "session_id", Stays),
        ("session_widget_html_stages", "session_id", Stays),
        ("session_widget_html_versions", "session_id", Stays),
        // A click whose prompt never came to the queue is offered once more.
        ("session_widget_interactions", "session_id", Stays),
        ("session_widgets", "session_id", Stays),
        ("session_work_leases", "session_id", Work),
        ("session_worker_task_observations", "session_id", Stays),
        (
            "session_worker_task_observations",
            "owner_acp_session_id",
            Other,
        ),
        // The session itself: see `session_import::COLUMNS`.
        ("sessions", "agent_session_id", Other),
        ("subagent_definitions", "parent_session_id", Stays),
        ("subagent_events", "session_id", Stays),
        ("subagent_notices", "parent_session_id", Work),
        ("subagent_sessions", "parent_session_id", Work),
        ("subagent_sessions", "child_session_id", Work),
        ("swarm_members", "session_id", Work),
        ("swarm_members", "forked_from_session_id", Stays),
        ("swarm_notices", "parent_session_id", Work),
        ("swarm_operations", "caller_session_id", Stays),
        ("swarms", "coordinator_session_id", Work),
        ("task_acknowledgements", "session_id", Stays),
        ("transcript_anchors", "session_id", Stays),
        ("turn_cache_backfill_state", "cursor_session_id", Stays),
        ("turn_cache_facts", "session_id", Stays),
        ("turn_cache_facts", "session_created_at_ms", Other),
        ("turn_cache_facts", "agent_session_id", Other),
        ("user_sessions", "session_id", Other),
        ("web_push_subscriptions", "enrolled_session_id", Other),
        ("workflow_agents", "parent_session_id", Work),
        ("workflow_agents", "session_id", Work),
        ("workflow_agents", "session_soft_deleted", Other),
        ("workflow_notices", "parent_session_id", Work),
        ("workflows", "parent_session_id", Work),
        (
            "worktree_deletions",
            "session_id",
            Open(Refusal::WorktreeDeletion, "TRUE"),
        ),
    ]
};

/// A row of `prompt_dispatches`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Dispatch {
    pub cmid: String,
    pub origin: DeliveryOrigin,
    pub sender: DeliveryOrigin,
    pub at_ms: i64,
    pub retired: bool,
    /// Zero in rows from before there was an order.
    pub seq: i64,
}

/// What the session answered to a move of a draft.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Transfer {
    pub id: String,
    pub record: String,
    pub answered_at_ms: i64,
    pub ended_at_ms: Option<i64>,
}

/// Everything of one session that its move has to know, at one moment.
#[derive(Clone, Debug, PartialEq)]
pub struct StoredSession {
    pub id: String,
    /// Every column of its row, as stored. JSON columns are text.
    pub columns: BTreeMap<String, Value>,
    /// Every setting whose key ends with the ID, by what stands before it.
    pub settings: BTreeMap<String, Value>,
    /// Every Provider that it uses or used.
    pub providers: Vec<String>,
    /// Oldest first.
    pub dispatches: Vec<Dispatch>,
    pub transfers: Vec<Transfer>,
    /// When the agent wants to be woken, and with which words.
    pub wakeup: Option<(i64, String)>,
    /// The Clear generation of its widgets.
    pub clear_generation: i64,
    /// What rows of other tables have against a move.
    pub open: Vec<Refusal>,
}

impl StoredSession {
    fn rows(&self, column: &str) -> Option<Vec<QueuedMessage>> {
        serde_json::from_str(self.columns.get(column)?.as_str()?).ok()
    }

    /// `None` when the column cannot be read.
    #[must_use]
    pub fn queue(&self) -> Option<Vec<QueuedMessage>> {
        self.rows("queue")
    }

    #[must_use]
    pub fn drafts(&self) -> Option<Vec<QueuedMessage>> {
        self.rows("drafts")
    }
}

impl Store {
    fn session_source(&self) -> Result<&SqliteStorage> {
        match &self.backend {
            StorageBackend::Sqlite(db) => Ok(db),
            StorageBackend::Postgres(_) => bail!("sessions move only out of SQLite"),
        }
    }

    /// Every session in the main Store, those in the Trash too.
    ///
    /// # Errors
    /// Outside SQLite, or when the Store cannot be read.
    pub async fn session_ids(&self) -> Result<Vec<String>> {
        let db = self.session_source()?;
        let ids = sql::query_scalar("SELECT id FROM sessions ORDER BY id");
        Ok(ids.fetch_all(&db.pool).await?)
    }

    /// Read a session in one snapshot. `None` when there is no such session.
    ///
    /// # Errors
    /// Outside SQLite, or when a row cannot be read.
    pub async fn stored_session(&self, session: &str) -> Result<Option<StoredSession>> {
        let db = self.session_source()?;
        let moved = self.work_in_ledger(session).await?;
        let mut tx = sql::begin(&db.pool).await?;
        let found = read(&mut tx, session, &moved).await?;
        sql::rollback(tx).await?;
        Ok(found)
    }

    /// Read before the transaction. Also an approval that has run out, like the view.
    async fn work_in_ledger(&self, session: &str) -> Result<MovedWork> {
        let work = self.moved_work(Some(session), i64::MIN).await;
        work.context("read the work of a session in the ledger")
    }
}

/// The same in a transaction of the caller. `moved` is its work in the ledger.
async fn read(
    db: &mut SqliteConnection,
    session: &str,
    moved: &MovedWork,
) -> Result<Option<StoredSession>> {
    let row = sql::query("SELECT * FROM sessions WHERE id=$1")
        .bind(session)
        .fetch_optional(&mut *db)
        .await
        .context("read the row of a session")?;
    let Some(row) = row else {
        return Ok(None);
    };
    let columns = (row.columns().iter())
        .map(|column| Ok((column.name().to_owned(), cell(&row, column.ordinal())?)))
        .collect::<Result<_>>()?;
    // Read by the end of the key, so that an unknown one is found as well.
    let stored: Vec<(String, String)> = sql::query_as(
        "SELECT substr(key,1,length(key)-length($1)), value FROM settings
         WHERE substr(key,-length($1)-1)=':'||$1",
    )
    .bind(session)
    .fetch_all(&mut *db)
    .await
    .context("read the settings of a session")?;
    let mut settings = BTreeMap::new();
    for (prefix, value) in stored {
        let value = serde_json::from_str(&value).context("a setting of a session")?;
        settings.insert(prefix, value);
    }
    let providers = sql::query_scalar(
        "SELECT provider FROM sessions WHERE id=$1
         UNION SELECT provider FROM session_agents WHERE session_id=$1 ORDER BY 1",
    )
    .bind(session)
    .fetch_all(&mut *db)
    .await
    .context("read the Providers of a session")?;
    let clear_generation: Option<i64> =
        sql::query_scalar("SELECT generation FROM session_widget_clears WHERE session_id=$1")
            .bind(session)
            .fetch_optional(&mut *db)
            .await
            .context("read the Clear generation of a session")?;
    let wakeup =
        sql::query_as("SELECT fire_at_ms, prompt FROM scheduled_wakeups WHERE session_id=$1")
            .bind(session)
            .fetch_optional(&mut *db)
            .await
            .context("read the wakeup of a session")?;
    Ok(Some(StoredSession {
        id: session.to_owned(),
        columns,
        settings,
        providers,
        dispatches: dispatches(db, session).await?,
        transfers: transfers(db, session).await?,
        wakeup,
        clear_generation: clear_generation.unwrap_or(0),
        open: open(db, session, moved).await?,
    }))
}

fn cell(row: &sqlx::sqlite::SqliteRow, at: usize) -> Result<Value> {
    let kind = row.try_get_raw(at)?;
    if kind.is_null() {
        return Ok(Value::Null);
    }
    Ok(match kind.type_info().name() {
        "TEXT" => Value::String(row.try_get_unchecked(at)?),
        "INTEGER" | "BOOLEAN" => row.try_get_unchecked::<i64, _>(at)?.into(),
        "REAL" => row.try_get_unchecked::<f64, _>(at)?.into(),
        other => bail!("a column of a session has the type {other}"),
    })
}

type RawDispatch = (String, String, String, i64, i64, i64);

async fn dispatches(db: &mut SqliteConnection, session: &str) -> Result<Vec<Dispatch>> {
    let rows: Vec<RawDispatch> = sql::query_as(
        "SELECT cmid, origin, trigger_origin, dispatched_at_ms, undelivered_retired, dispatch_seq
         FROM prompt_dispatches WHERE session_id=$1
         ORDER BY dispatch_seq, dispatched_at_ms, cmid",
    )
    .bind(session)
    .fetch_all(db)
    .await
    .context("read the dispatches of a session")?;
    let decoded = rows
        .into_iter()
        .map(|(cmid, origin, sender, at_ms, retired, seq)| {
            Ok(Dispatch {
                cmid,
                origin: serde_json::from_str(&origin).context("the origin of a dispatch")?,
                sender: serde_json::from_str(&sender).context("the sender of a dispatch")?,
                at_ms,
                retired: retired != 0,
                seq,
            })
        });
    decoded.collect()
}

async fn transfers(db: &mut SqliteConnection, session: &str) -> Result<Vec<Transfer>> {
    let rows: Vec<(String, String, i64, Option<i64>)> = sql::query_as(
        "SELECT transfer_id, record, answered_at_ms, ended_at_ms
         FROM session_draft_transfers WHERE session_id=$1 ORDER BY transfer_id",
    )
    .bind(session)
    .fetch_all(db)
    .await
    .context("read the draft transfers of a session")?;
    let transfer = |(id, record, answered_at_ms, ended_at_ms)| Transfer {
        id,
        record,
        answered_at_ms,
        ended_at_ms,
    };
    Ok(rows.into_iter().map(transfer).collect())
}

async fn open(db: &mut SqliteConnection, session: &str, moved: &MovedWork) -> Result<Vec<Refusal>> {
    let mut found = Vec::new();
    for (table, column, rows) in TABLES {
        let Rows::Open(refusal, condition) = rows else {
            continue;
        };
        let any = format!("SELECT EXISTS(SELECT 1 FROM {table} WHERE {column}=$1 AND {condition})");
        let any: bool = sql::query_scalar(&any)
            .bind(session)
            .fetch_one(&mut *db)
            .await
            .with_context(|| format!("read {table}"))?;
        if any && !found.contains(refusal) {
            found.push(refusal.clone());
        }
    }
    let domains: i64 = sql::query_scalar(&format!("SELECT {MOVED}"))
        .fetch_one(&mut *db)
        .await
        .context("count what the ledger has")?;
    ensure!(
        domains == moved.domains,
        "work has moved to the ledger meanwhile"
    );
    let here: Vec<String> = sql::query_scalar(concat!(
        "SELECT work_kind FROM session_work AS work
         WHERE session_id=$1 AND work_kind<>'scheduled_wakeup'",
        work_here!()
    ))
    .bind(session)
    .fetch_all(&mut *db)
    .await
    .context("read the work of a session")?;
    let there = moved.rows.iter().map(|row| row.work_kind.clone());
    let kinds: BTreeSet<_> = here.into_iter().chain(there).collect();
    found.extend(kinds.into_iter().map(Refusal::Work));
    Ok(found)
}

#[cfg(test)]
pub(crate) async fn schema(store: &Store) -> Vec<(String, String)> {
    let db = store.session_source().unwrap();
    sql::query_as(
        "SELECT t.name, c.name FROM sqlite_master t JOIN pragma_table_info(t.name) c
         WHERE t.type='table' ORDER BY 1, 2",
    )
    .fetch_all(&db.pool)
    .await
    .unwrap()
}
