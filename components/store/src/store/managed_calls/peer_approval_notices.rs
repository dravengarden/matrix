//! Durable S3 peer-watch and approval-outcome notice ledgers
//! (`peer_notices`, `approval_notices`).
//!
//! Both ledgers share the claim, dispatch, echo-projection and recovery
//! contract of the other notice ledgers (`notice_delivery`), keyed on
//! `COALESCE(delivery_cmid, completion_id)`. This module owns their creation,
//! reminder withdrawal, delivery-cmid rebinding, trusted dispatch provenance
//! and the cross-ledger retirement of irrecoverable `dispatch_unconfirmed`
//! attempts.

use super::notice_delivery::{NoticeDeliveryState, kind_key, kind_table};
use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::agent_model::{APPROVAL_NOTICE_PREFIX, NoticeKind, PEER_NOTICE_PREFIX};
use crate::model::QueuedMessage;
use crate::prompt_origin::DeliveryOrigin;
use crate::store::ledger_place::from_place;
use crate::store::notices::{ledger::NoticeTables, reads as rows, watches::WatchTables};
use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod tests;

/// Which peer notice produced a `peer_notices` row.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum PeerNoticeKind {
    Single,
    Wave,
    Reminder,
    LegacyWave,
    SignalDigest,
}

impl PeerNoticeKind {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Single => "single",
            Self::Wave => "wave",
            Self::Reminder => "reminder",
            Self::LegacyWave => "legacy_wave",
            Self::SignalDigest => "signal_digest",
        }
    }

    pub(in crate::store) fn parse(raw: &str) -> Result<Self> {
        Ok(match raw {
            "single" => Self::Single,
            "wave" => Self::Wave,
            "reminder" => Self::Reminder,
            "legacy_wave" => Self::LegacyWave,
            "signal_digest" => Self::SignalDigest,
            other => bail!("unknown peer_notices.notice_kind {other:?}"),
        })
    }
}

/// Outcome an `approval_notices` row reports.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ApprovalNoticeOutcome {
    Declined,
    Failed,
}

impl ApprovalNoticeOutcome {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::Declined => "declined",
            Self::Failed => "failed",
        }
    }

    pub(in crate::store) fn parse(raw: &str) -> Result<Self> {
        Ok(match raw {
            "declined" => Self::Declined,
            "failed" => Self::Failed,
            other => bail!("unknown approval_notices.outcome {other:?}"),
        })
    }
}

/// `approval-notice:<approval_id>:<declined|failed>`.
#[must_use]
pub fn approval_notice_completion_id(approval_id: &str, outcome: ApprovalNoticeOutcome) -> String {
    format!("{APPROVAL_NOTICE_PREFIX}{approval_id}:{}", outcome.code())
}

/// The shared delivery-ledger fields of a peer or approval notice.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NoticeLedgerFields {
    pub completion_id: String,
    pub parent_session_id: String,
    pub clear_generation: i64,
    pub state: NoticeDeliveryState,
    pub dispatch_started_at_ms: Option<i64>,
    pub dispatch_command_id: Option<String>,
    pub dispatch_worker_epoch: Option<String>,
    pub echo_seq: Option<i64>,
    pub reason: Option<String>,
    pub last_undelivered_key: Option<String>,
    pub notice_text: String,
    /// Reserved rebinding of the queued/dispatched `cmid`; `None` delivers
    /// under `completion_id`.
    pub delivery_cmid: Option<String>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

impl NoticeLedgerFields {
    /// The `cmid` this notice is queued, dispatched and echoed under.
    #[must_use]
    pub fn effective_cmid(&self) -> &str {
        self.delivery_cmid.as_deref().unwrap_or(&self.completion_id)
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerNoticeRecord {
    pub ledger: NoticeLedgerFields,
    pub notice_kind: PeerNoticeKind,
    pub membership_available: bool,
    pub member_keys: Vec<String>,
    pub startup_failure_json: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApprovalNoticeRecord {
    pub ledger: NoticeLedgerFields,
    pub approval_id: String,
    pub outcome: ApprovalNoticeOutcome,
}

/// A new `peer_notices` row, always created `enqueued`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewPeerNotice {
    pub completion_id: String,
    /// The recipient: the session whose prompt the watch observed.
    pub parent_session_id: String,
    pub notice_kind: PeerNoticeKind,
    pub membership_available: bool,
    pub member_keys: Vec<String>,
    pub startup_failure_json: Option<String>,
    pub clear_generation: i64,
    pub notice_text: String,
    pub now_ms: i64,
}

/// Exact identity of a `peer_watches` row.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PeerWatchKey {
    pub sender: String,
    pub target: String,
    pub prompt: String,
    pub generation: String,
}

/// A queue/drafts snapshot persisted in the same transaction as a ledger
/// mutation.
#[derive(Debug, Clone, Copy)]
pub struct PendingSnapshot<'a> {
    pub queue: &'a [QueuedMessage],
    pub drafts: &'a [QueuedMessage],
}

/// Result of committing a peer notice.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PeerNoticeCommit {
    /// Inserted; listed watches retired and the snapshot (if any) written.
    Inserted,
    /// The same `completion_id` already exists; nothing changed.
    AlreadyExists,
    /// The recipient is missing or soft-deleted; nothing changed.
    RecipientUnavailable,
}

/// Terminal retirement reasons for an irrecoverable `dispatch_unconfirmed`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum IrrecoverableReason {
    DispatchIrrecoverable,
    ParentDeleted,
}

impl IrrecoverableReason {
    #[must_use]
    pub const fn code(self) -> &'static str {
        match self {
            Self::DispatchIrrecoverable => "dispatch_irrecoverable",
            Self::ParentDeleted => "parent_deleted",
        }
    }
}

/// A `dispatch_unconfirmed` notice awaiting promotion or retirement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UnconfirmedNotice {
    pub kind: NoticeKind,
    pub parent_session_id: String,
    pub completion_id: String,
    pub effective_cmid: String,
    pub dispatch_worker_epoch: Option<String>,
    pub created_at_ms: i64,
}

/// Classification of the authoritative `prompt_dispatches` row for a
/// notice's effective cmid (roll-forward reconciliation steps 4-6).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum NoticeDispatchProvenance {
    /// No dispatch row exists.
    Absent,
    /// A Cowboy dispatch with this notice kind's trusted origin.
    Trusted { undelivered_retired: bool },
    /// A dispatch row with any other origin (for example a pre-S3 client
    /// message that used the reserved prefix).
    Foreign,
}

const LEDGER_COLS: &str = "completion_id, parent_session_id, clear_generation, state, \
    dispatch_started_at_ms, dispatch_command_id, dispatch_worker_epoch, echo_seq, reason, \
    last_undelivered_key, notice_text, delivery_cmid, created_at_ms, updated_at_ms";

#[derive(sqlx::FromRow)]
struct LedgerRow {
    completion_id: String,
    parent_session_id: String,
    clear_generation: i64,
    state: String,
    dispatch_started_at_ms: Option<i64>,
    dispatch_command_id: Option<String>,
    dispatch_worker_epoch: Option<String>,
    echo_seq: Option<i64>,
    reason: Option<String>,
    last_undelivered_key: Option<String>,
    notice_text: String,
    delivery_cmid: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl LedgerRow {
    fn decode(self) -> Result<NoticeLedgerFields> {
        Ok(NoticeLedgerFields {
            completion_id: self.completion_id,
            parent_session_id: self.parent_session_id,
            clear_generation: self.clear_generation,
            state: NoticeDeliveryState::parse(&self.state)?,
            dispatch_started_at_ms: self.dispatch_started_at_ms,
            dispatch_command_id: self.dispatch_command_id,
            dispatch_worker_epoch: self.dispatch_worker_epoch,
            echo_seq: self.echo_seq,
            reason: self.reason,
            last_undelivered_key: self.last_undelivered_key,
            notice_text: self.notice_text,
            delivery_cmid: self.delivery_cmid,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct PeerRow {
    #[sqlx(flatten)]
    ledger: LedgerRow,
    notice_kind: String,
    membership_available: i64,
    member_keys_json: String,
    startup_failure_json: Option<String>,
}

impl PeerRow {
    fn decode(self) -> Result<PeerNoticeRecord> {
        Ok(PeerNoticeRecord {
            ledger: self.ledger.decode()?,
            notice_kind: PeerNoticeKind::parse(&self.notice_kind)?,
            membership_available: self.membership_available != 0,
            member_keys: serde_json::from_str(&self.member_keys_json)
                .context("decode peer_notices.member_keys_json")?,
            startup_failure_json: self.startup_failure_json,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ApprovalRow {
    #[sqlx(flatten)]
    ledger: LedgerRow,
    approval_id: String,
    outcome: String,
}

impl ApprovalRow {
    fn decode(self) -> Result<ApprovalNoticeRecord> {
        Ok(ApprovalNoticeRecord {
            ledger: self.ledger.decode()?,
            approval_id: self.approval_id,
            outcome: ApprovalNoticeOutcome::parse(&self.outcome)?,
        })
    }
}

fn peer_select() -> String {
    format!(
        "SELECT {LEDGER_COLS}, notice_kind, CAST(membership_available AS BIGINT) AS membership_available, \
         member_keys_json, startup_failure_json FROM peer_notices"
    )
}

fn approval_select() -> String {
    format!("SELECT {LEDGER_COLS}, approval_id, outcome FROM approval_notices")
}

const UNSETTLED: &str = "(state IN ('enqueued', 'accepted') \
    OR (state = 'unknown' AND reason IN ('worker_stopped', 'turn_unconfirmed') AND echo_seq IS NOT NULL))";

fn page_sql(select: &str, after: bool) -> String {
    if after {
        format!(
            "{select} WHERE {UNSETTLED} \
             AND (created_at_ms > $1 OR (created_at_ms = $1 AND completion_id > $2)) \
             ORDER BY created_at_ms ASC, completion_id ASC LIMIT $3"
        )
    } else {
        format!("{select} WHERE {UNSETTLED} ORDER BY created_at_ms ASC, completion_id ASC LIMIT $1")
    }
}

/// Reserved namespace (`session-notice:rebind:` / `approval-notice:rebind:`)
/// for a fresh delivery cmid bound by [`Store::rebind_notice_delivery_cmid`];
/// callers append a fresh UUID.
#[must_use]
pub fn rebind_prefix(kind: NoticeKind) -> Option<String> {
    match kind {
        NoticeKind::Peer => Some(format!("{PEER_NOTICE_PREFIX}rebind:")),
        NoticeKind::Approval => Some(format!("{APPROVAL_NOTICE_PREFIX}rebind:")),
        _ => None,
    }
}

fn check_peer_notice(notice: &NewPeerNotice, watches: &[PeerWatchKey]) -> Result<()> {
    ensure!(
        NoticeKind::from_cmid(&notice.completion_id) == Some(NoticeKind::Peer),
        "invalid peer notice completion_id"
    );
    ensure!(
        notice.notice_kind != PeerNoticeKind::Reminder || watches.is_empty(),
        "a reminder never retires its watch"
    );
    ensure!(
        watches
            .iter()
            .all(|watch| watch.sender == notice.parent_session_id),
        "a peer notice only retires watches its recipient sent"
    );
    Ok(())
}

fn pending_json(snapshot: PendingSnapshot<'_>) -> Result<(serde_json::Value, serde_json::Value)> {
    let mut queue = serde_json::to_value(snapshot.queue).context("serialize queue")?;
    let mut drafts = serde_json::to_value(snapshot.drafts).context("serialize drafts")?;
    crate::store::strip_nul(&mut queue);
    crate::store::strip_nul(&mut drafts);
    Ok((queue, drafts))
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

impl Store {
    /// Read a peer notice by its logical `completion_id` or rebound cmid.
    pub async fn peer_notice(&self, parent: &str, cmid: &str) -> Result<Option<PeerNoticeRecord>> {
        let of = (parent.to_owned(), cmid.to_owned());
        from_place!(
            self,
            NoticeTables,
            dispatch!(self, peer_notice(parent, cmid)),
            move |db| rows::of_peer(db, &of.0, &of.1)
        )
    }

    /// Read an approval outcome notice by `completion_id` or rebound cmid.
    pub async fn approval_notice(
        &self,
        parent: &str,
        cmid: &str,
    ) -> Result<Option<ApprovalNoticeRecord>> {
        let of = (parent.to_owned(), cmid.to_owned());
        from_place!(
            self,
            NoticeTables,
            dispatch!(self, approval_notice(parent, cmid)),
            move |db| rows::of_approval(db, &of.0, &of.1)
        )
    }

    /// Atomically insert a peer notice (single, wave, legacy wave or signal
    /// digest), retire the exact watches it settles and persist the
    /// recipient's queue snapshot carrying it. The recipient session row is
    /// locked first (canonical order) and must not be soft-deleted.
    pub async fn commit_peer_notice_and_retire_watches(
        &self,
        notice: &NewPeerNotice,
        watches: &[PeerWatchKey],
        pending: Option<PendingSnapshot<'_>>,
    ) -> Result<PeerNoticeCommit> {
        let _watches = self.change_in_main::<WatchTables>().await?;
        let _notices = self.change_in_main::<NoticeTables>().await?;
        check_peer_notice(notice, watches)?;
        ensure!(
            watches.is_empty() || pending.is_some(),
            "retiring peer watches requires the recipient queue snapshot carrying the notice"
        );
        if let Some(snapshot) = pending {
            // Rollback safety: the queue copy must exist (and be trusted)
            // before the watch that could regenerate it is retired.
            let trusted = DeliveryOrigin::Cowboy {
                source: "session_notice".to_owned(),
            };
            ensure!(
                snapshot.queue.iter().any(|row| {
                    row.cmid.as_deref() == Some(notice.completion_id.as_str())
                        && row.origin.as_ref() == Some(&trusted)
                }),
                "queue snapshot lacks the trusted Cowboy copy of {}",
                notice.completion_id
            );
        }
        let pending = pending.map(pending_json).transpose()?;
        dispatch!(
            self,
            commit_peer_notice(notice, watches, pending.as_ref(), false)
        )
    }

    /// Record a notice for a recipient that has moved, and retire the watches
    /// that it settles. The row waits here until the recipient has queued it;
    /// its old row is not asked and its old queue not written.
    pub async fn record_told_peer_notice(
        &self,
        notice: &NewPeerNotice,
        watches: &[PeerWatchKey],
    ) -> Result<PeerNoticeCommit> {
        let _watches = self.change_in_main::<WatchTables>().await?;
        let _notices = self.change_in_main::<NoticeTables>().await?;
        check_peer_notice(notice, watches)?;
        dispatch!(self, commit_peer_notice(notice, watches, None, true))
    }

    /// Insert an advisory reminder (`session-notice:<target>:<prompt>:r<n>`)
    /// without retiring its watch.
    pub async fn insert_peer_reminder_notice(
        &self,
        notice: &NewPeerNotice,
        pending: Option<PendingSnapshot<'_>>,
    ) -> Result<PeerNoticeCommit> {
        ensure!(
            notice.notice_kind == PeerNoticeKind::Reminder,
            "reminder notice kind required"
        );
        self.commit_peer_notice_and_retire_watches(notice, &[], pending)
            .await
    }

    /// Insert a signal digest (`session-notice:signal-digest:<uuid>`), which
    /// has no watch membership.
    pub async fn insert_signal_digest_notice(
        &self,
        notice: &NewPeerNotice,
        pending: Option<PendingSnapshot<'_>>,
    ) -> Result<PeerNoticeCommit> {
        ensure!(
            notice.notice_kind == PeerNoticeKind::SignalDigest
                && !notice.membership_available
                && notice.member_keys.is_empty()
                && notice
                    .completion_id
                    .starts_with(&format!("{PEER_NOTICE_PREFIX}signal-digest:")),
            "invalid signal digest notice"
        );
        self.commit_peer_notice_and_retire_watches(notice, &[], pending)
            .await
    }

    /// Retire an unclaimed reminder (`enqueued`, never claimed, never echoed)
    /// as `unknown/withdrawn` together with the queue snapshot that removes
    /// its copy. Claimed, accepted or echoed reminders are never withdrawn.
    pub async fn withdraw_unclaimed_peer_reminder(
        &self,
        parent: &str,
        completion_id: &str,
        pending: PendingSnapshot<'_>,
        now_ms: i64,
    ) -> Result<bool> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        let pending = pending_json(pending)?;
        dispatch!(
            self,
            withdraw_unclaimed_peer_reminder(parent, completion_id, &pending, now_ms)
        )
    }

    /// Bind a fresh reserved `delivery_cmid` to an unclaimed, unechoed
    /// `enqueued` peer/approval notice whose original cmid is occupied by a
    /// foreign dispatch. Returns the effective delivery cmid afterwards (the
    /// existing binding when one already exists), or `None` when the row is
    /// missing or no longer rebindable.
    pub async fn rebind_notice_delivery_cmid(
        &self,
        parent: &str,
        completion_id: &str,
        delivery_cmid: &str,
        now_ms: i64,
    ) -> Result<Option<String>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        let kind = NoticeKind::from_cmid(completion_id);
        let prefix = kind.and_then(rebind_prefix);
        ensure!(
            prefix.is_some_and(|prefix| delivery_cmid.starts_with(&prefix)),
            "delivery cmid must use the reserved rebind namespace of its ledger"
        );
        let table = kind_table(kind.expect("checked rebindable kind"));
        dispatch!(
            self,
            rebind_notice_delivery_cmid(table, parent, completion_id, delivery_cmid, now_ms)
        )
    }

    /// Terminally retire a `dispatch_unconfirmed` notice in any ledger once
    /// recovery proved no in-flight record or live worker epoch remains (or
    /// the recipient is soft-deleted). `cmid` is the effective delivery cmid.
    pub async fn retire_irrecoverable_dispatch_unconfirmed(
        &self,
        parent: &str,
        cmid: &str,
        reason: IrrecoverableReason,
        now_ms: i64,
    ) -> Result<bool> {
        let kind = NoticeKind::from_cmid(cmid).context("untracked notice cmid")?;
        let _here = self.change_notice_in_main(kind).await?;
        dispatch!(
            self,
            retire_dispatch_unconfirmed(kind, parent, cmid, reason.code(), now_ms)
        )
    }

    /// Page `dispatch_unconfirmed` notices of every ledger, ordered by
    /// `(created_at_ms, completion_id)` per ledger in [`NoticeKind::ALL`] order.
    pub async fn dispatch_unconfirmed_notices(
        &self,
        kind: NoticeKind,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<UnconfirmedNotice>> {
        ensure!(limit > 0 && limit <= 1000, "invalid notice page limit");
        let _here = self.change_notice_in_main(kind).await?;
        dispatch!(self, dispatch_unconfirmed_notices(kind, after, limit))
    }

    /// Classify the authoritative `prompt_dispatches` row for `(parent, cmid)`.
    pub async fn notice_dispatch_provenance(
        &self,
        parent: &str,
        cmid: &str,
    ) -> Result<NoticeDispatchProvenance> {
        let kind = NoticeKind::from_cmid(cmid).context("untracked notice cmid")?;
        let Some(record) = self.prompt_dispatch(parent, cmid).await? else {
            return Ok(NoticeDispatchProvenance::Absent);
        };
        Ok(match &record.origin {
            DeliveryOrigin::Cowboy { source }
                if kind.cowboy_sources().contains(&source.as_str()) =>
            {
                NoticeDispatchProvenance::Trusted {
                    undelivered_retired: record.undelivered_retired,
                }
            }
            _ => NoticeDispatchProvenance::Foreign,
        })
    }

    pub async fn unsettled_peer_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<PeerNoticeRecord>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        ensure!(limit > 0 && limit <= 1000, "invalid notice page limit");
        dispatch!(self, unsettled_peer_notices_page(after, limit))
    }

    pub async fn unsettled_approval_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<ApprovalNoticeRecord>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        ensure!(limit > 0 && limit <= 1000, "invalid notice page limit");
        dispatch!(self, unsettled_approval_notices_page(after, limit))
    }
}

macro_rules! notices_impl {
    (
        $backend:ty,
        $begin:literal,
        $for_update:literal,
        $deleted:literal,
        $max_fn:literal,
        $update_pending:literal,
        $bind_now_for_pending:expr
    ) => {
        impl $backend {
            async fn peer_notice(&self, parent: &str, cmid: &str) -> Result<Option<PeerNoticeRecord>> {
                let sql = format!(
                    "{} WHERE parent_session_id = $1 AND (completion_id = $2 OR delivery_cmid = $2)",
                    peer_select()
                );
                sql::query_as::<_, PeerRow>(&sql)
                    .bind(parent)
                    .bind(cmid)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(PeerRow::decode)
                    .transpose()
            }

            async fn approval_notice(
                &self,
                parent: &str,
                cmid: &str,
            ) -> Result<Option<ApprovalNoticeRecord>> {
                let sql = format!(
                    "{} WHERE parent_session_id = $1 AND (completion_id = $2 OR delivery_cmid = $2)",
                    approval_select()
                );
                sql::query_as::<_, ApprovalRow>(&sql)
                    .bind(parent)
                    .bind(cmid)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(ApprovalRow::decode)
                    .transpose()
            }

            async fn commit_peer_notice(
                &self,
                notice: &NewPeerNotice,
                watches: &[PeerWatchKey],
                pending: Option<&(serde_json::Value, serde_json::Value)>,
                moved: bool,
            ) -> Result<PeerNoticeCommit> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "peer_notices::commit").await?;
                let live: Option<String> = sql::query_scalar(concat!(
                    "SELECT id FROM sessions WHERE id = $1 AND ", $deleted, " IS NULL", $for_update
                ))
                .bind(&notice.parent_session_id)
                .fetch_optional(&mut *tx)
                .await?;
                if !moved && live.is_none() {
                    sql::rollback(tx).await?;
                    return Ok(PeerNoticeCommit::RecipientUnavailable);
                }
                let inserted = sql::query(
                    "INSERT INTO peer_notices \
                     (completion_id, parent_session_id, notice_kind, membership_available, \
                      member_keys_json, startup_failure_json, clear_generation, state, \
                      notice_text, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, 'enqueued', $8, $9, $9) \
                     ON CONFLICT (completion_id) DO NOTHING",
                )
                .bind(&notice.completion_id)
                .bind(&notice.parent_session_id)
                .bind(notice.notice_kind.code())
                .bind(i32::from(notice.membership_available))
                .bind(serde_json::to_string(&notice.member_keys)?)
                .bind(notice.startup_failure_json.as_deref())
                .bind(notice.clear_generation)
                .bind(&notice.notice_text)
                .bind(notice.now_ms)
                .execute(&mut *tx)
                .await?
                .rows_affected();
                if inserted == 0 {
                    sql::rollback(tx).await?;
                    return Ok(PeerNoticeCommit::AlreadyExists);
                }
                if let Some((queue, drafts)) = pending {
                    let query = sql::query($update_pending).bind(queue).bind(drafts);
                    let query = if $bind_now_for_pending {
                        query.bind(notice.now_ms).bind(&notice.parent_session_id)
                    } else {
                        query.bind(&notice.parent_session_id)
                    };
                    query.execute(&mut *tx).await?;
                }
                for watch in watches {
                    sql::query(
                        "DELETE FROM peer_watches \
                         WHERE sender = $1 AND target = $2 AND prompt = $3 AND generation = $4",
                    )
                    .bind(&notice.parent_session_id)
                    .bind(&watch.target)
                    .bind(&watch.prompt)
                    .bind(&watch.generation)
                    .execute(&mut *tx)
                    .await?;
                }
                sql::commit(tx).await?;
                Ok(PeerNoticeCommit::Inserted)
            }

            async fn withdraw_unclaimed_peer_reminder(
                &self,
                parent: &str,
                completion_id: &str,
                pending: &(serde_json::Value, serde_json::Value),
                now_ms: i64,
            ) -> Result<bool> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "peer_notices::withdraw_reminder").await?;
                // Canonical order: the recipient session row before its
                // ledger row (event persistence locks in the same order).
                sql::query(concat!("SELECT id FROM sessions WHERE id = $1", $for_update))
                    .bind(parent)
                    .fetch_optional(&mut *tx)
                    .await?;
                let sql = format!(
                    "UPDATE peer_notices \
                     SET state = 'unknown', reason = 'withdrawn', \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND completion_id = $2 \
                       AND notice_kind = 'reminder' AND state = 'enqueued' \
                       AND dispatch_started_at_ms IS NULL AND echo_seq IS NULL",
                    $max_fn
                );
                let updated = sql::query(&sql)
                    .bind(parent)
                    .bind(completion_id)
                    .bind(now_ms)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                if updated == 0 {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let query = sql::query($update_pending).bind(&pending.0).bind(&pending.1);
                let query = if $bind_now_for_pending {
                    query.bind(now_ms).bind(parent)
                } else {
                    query.bind(parent)
                };
                query.execute(&mut *tx).await?;
                sql::commit(tx).await?;
                Ok(true)
            }

            async fn rebind_notice_delivery_cmid(
                &self,
                table: &str,
                parent: &str,
                completion_id: &str,
                delivery_cmid: &str,
                now_ms: i64,
            ) -> Result<Option<String>> {
                let sql = format!(
                    "UPDATE {table} \
                     SET delivery_cmid = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE parent_session_id = $1 AND completion_id = $2 \
                       AND delivery_cmid IS NULL AND state = 'enqueued' \
                       AND dispatch_started_at_ms IS NULL AND echo_seq IS NULL",
                    $max_fn
                );
                sql::query(&sql)
                    .bind(parent)
                    .bind(completion_id)
                    .bind(delivery_cmid)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?;
                let read = format!(
                    "SELECT delivery_cmid FROM {table} WHERE parent_session_id = $1 AND completion_id = $2"
                );
                let bound: Option<Option<String>> = sql::query_scalar(&read)
                    .bind(parent)
                    .bind(completion_id)
                    .fetch_optional(&self.pool)
                    .await?;
                Ok(bound.flatten())
            }

            async fn retire_dispatch_unconfirmed(
                &self,
                kind: NoticeKind,
                parent: &str,
                cmid: &str,
                reason: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let table = kind_table(kind);
                let key = kind_key(kind, None);
                let sql = format!(
                    "UPDATE {table} \
                     SET reason = $3, dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
                         dispatch_worker_epoch = NULL, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE parent_session_id = $1 AND {key} = $2 \
                       AND state = 'unknown' AND reason = 'dispatch_unconfirmed' AND echo_seq IS NULL",
                    $max_fn
                );
                Ok(sql::query(&sql)
                    .bind(parent)
                    .bind(cmid)
                    .bind(reason)
                    .bind(now_ms)
                    .execute(&self.pool)
                    .await?
                    .rows_affected()
                    == 1)
            }

            async fn dispatch_unconfirmed_notices(
                &self,
                kind: NoticeKind,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<UnconfirmedNotice>> {
                let table = kind_table(kind);
                let key = kind_key(kind, None);
                let select = format!(
                    "SELECT parent_session_id, completion_id, {key}, dispatch_worker_epoch, created_at_ms \
                     FROM {table} WHERE state = 'unknown' AND reason = 'dispatch_unconfirmed'"
                );
                let rows: Vec<(String, String, String, Option<String>, i64)> =
                    if let Some((after_ms, after_id)) = after {
                        let sql = format!(
                            "{select} AND (created_at_ms > $1 OR (created_at_ms = $1 AND completion_id > $2)) \
                             ORDER BY created_at_ms ASC, completion_id ASC LIMIT $3"
                        );
                        sql::query_as(&sql)
                            .bind(after_ms)
                            .bind(after_id)
                            .bind(limit)
                            .fetch_all(&self.pool)
                            .await?
                    } else {
                        let sql = format!(
                            "{select} ORDER BY created_at_ms ASC, completion_id ASC LIMIT $1"
                        );
                        sql::query_as(&sql).bind(limit).fetch_all(&self.pool).await?
                    };
                Ok(rows
                    .into_iter()
                    .map(|(parent_session_id, completion_id, effective_cmid, dispatch_worker_epoch, created_at_ms)| {
                        UnconfirmedNotice {
                            kind,
                            parent_session_id,
                            completion_id,
                            effective_cmid,
                            dispatch_worker_epoch,
                            created_at_ms,
                        }
                    })
                    .collect())
            }

            async fn unsettled_peer_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<PeerNoticeRecord>> {
                let sql = page_sql(&peer_select(), after.is_some());
                let query = sql::query_as::<_, PeerRow>(&sql);
                let rows = match after {
                    Some((after_ms, after_id)) => {
                        query.bind(after_ms).bind(after_id).bind(limit).fetch_all(&self.pool).await?
                    }
                    None => query.bind(limit).fetch_all(&self.pool).await?,
                };
                rows.into_iter().map(PeerRow::decode).collect()
            }

            async fn unsettled_approval_notices_page(
                &self,
                after: Option<(i64, &str)>,
                limit: i64,
            ) -> Result<Vec<ApprovalNoticeRecord>> {
                let sql = page_sql(&approval_select(), after.is_some());
                let query = sql::query_as::<_, ApprovalRow>(&sql);
                let rows = match after {
                    Some((after_ms, after_id)) => {
                        query.bind(after_ms).bind(after_id).bind(limit).fetch_all(&self.pool).await?
                    }
                    None => query.bind(limit).fetch_all(&self.pool).await?,
                };
                rows.into_iter().map(ApprovalRow::decode).collect()
            }
        }
    };
}

notices_impl!(
    PostgresStorage,
    "BEGIN",
    " FOR UPDATE",
    "deleted_at",
    "GREATEST",
    "UPDATE sessions SET queue = $1, drafts = $2, updated_at = now() WHERE id = $3",
    false
);

notices_impl!(
    SqliteStorage,
    "BEGIN IMMEDIATE",
    "",
    "deleted_at_ms",
    "MAX",
    "UPDATE sessions SET queue = ?1, drafts = ?2, updated_at_ms = ?3 WHERE id = ?4",
    true
);
