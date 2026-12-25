//! Durable managed-call policy and restricted-preset approvals
//! (`managed_call_approvals`, `managed_call_approval_revisions`).
//!
//! Every mutation follows the canonical lock order: the parent `sessions`
//! row(s) in ascending id order (`FOR UPDATE` on PostgreSQL, `BEGIN
//! IMMEDIATE` on SQLite) → `managed_call_approval_revisions` →
//! `managed_call_approvals` → `approval_notices`. Admission refuses a trashed
//! or soft-deleted parent. An approval instance (`approval_id`) is bound to
//! its canonical `request_fingerprint`; a different fingerprint under the
//! same live `(parent, request_id, scope_kind, scope_value)` key is a
//! conflict and never inherits the earlier decision.

use self::steps::Step;
use super::ledger::{CallTables, approval_reads as rows};
use super::peer_approval_notices::{ApprovalNoticeOutcome, approval_notice_completion_id};
use super::{PostgresStorage, SqliteStorage, StorageBackend, Store};
use crate::store::ledger_place::from_place;
use crate::store::observed_sql as sql;
use crate::store::session_fence::Pass;
use anyhow::{Result, bail, ensure};
use serde::{Deserialize, Serialize};

#[cfg(test)]
mod launch_tests;
mod moved;
pub(super) use moved::CALL_WAS_FASTER;
pub mod steps;
#[cfg(test)]
mod tests;

/// A person or a launch still has to do something with it.
macro_rules! open_row {
    () => {
        "(state = 'waiting' OR (state = 'decided' AND deferred_dispatch_state = 'pending'))"
    };
}

macro_rules! code_enum {
    ($name:ident { $($variant:ident => $code:literal),+ $(,)? }) => {
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
        #[serde(rename_all = "snake_case")]
        pub enum $name { $($variant),+ }

        impl $name {
            #[must_use]
            pub const fn code(self) -> &'static str {
                match self { $(Self::$variant => $code),+ }
            }

            fn parse(raw: &str) -> Result<Self> {
                match raw {
                    $($code => Ok(Self::$variant),)+
                    other => bail!(concat!("unknown ", stringify!($name), " {:?}"), other),
                }
            }
        }
    };
}

code_enum!(ApprovalScopeKind { Policy => "policy", Preset => "preset" });
code_enum!(ApprovalState {
    Waiting => "waiting",
    Decided => "decided",
    Admitted => "admitted",
    Expired => "expired",
    Discarded => "discarded",
});
code_enum!(ApprovalDecision { Once => "once", Session => "session", Decline => "decline" });
code_enum!(PolicyApplyState { Pending => "pending", Applied => "applied" });
code_enum!(DeferredDispatchState {
    Pending => "pending",
    Dispatched => "dispatched",
    Notified => "notified",
    Discarded => "discarded",
});

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ManagedCallApproval {
    pub approval_id: String,
    pub parent_session_id: String,
    pub request_id: String,
    pub scope_kind: ApprovalScopeKind,
    pub scope_value: String,
    pub request_fingerprint: String,
    pub agent: String,
    pub purpose_json: String,
    pub summary: String,
    pub reason: String,
    pub preset: Option<String>,
    pub state: ApprovalState,
    pub decision: Option<ApprovalDecision>,
    pub policy_apply_state: Option<PolicyApplyState>,
    pub deferred_call_json: Option<String>,
    pub deferred_dispatch_state: Option<DeferredDispatchState>,
    pub deferred_call_id: Option<String>,
    pub seen_at_ms: Option<i64>,
    pub expires_at_ms: i64,
    pub decided_at_ms: Option<i64>,
    pub created_at_ms: i64,
    pub updated_at_ms: i64,
}

/// A new `waiting` approval instance.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewApproval {
    pub approval_id: String,
    pub parent_session_id: String,
    pub request_id: String,
    pub scope_kind: ApprovalScopeKind,
    pub scope_value: String,
    pub request_fingerprint: String,
    pub agent: String,
    pub purpose_json: String,
    pub summary: String,
    pub reason: String,
    pub preset: Option<String>,
    /// Serialized pre-admission deferred MCP call, launched once approved.
    pub deferred_call_json: Option<String>,
    pub expires_at_ms: i64,
    pub now_ms: i64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RecordApprovalOutcome {
    /// Inserted as `waiting`; the parent's prompt revision advanced.
    Recorded {
        approval: ManagedCallApproval,
        prompt_revision: i64,
    },
    /// A live instance with the identical fingerprint already exists.
    Existing(ManagedCallApproval),
    /// A live instance under the same key carries another fingerprint
    /// (`approval_request_conflict`).
    Conflict(ManagedCallApproval),
    /// The parent is missing, trashed or soft-deleted.
    ParentUnavailable,
    /// The parent's actor cannot ask for an approval yet.
    ParentHasMoved,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ApprovalLookup {
    Missing,
    Conflict(ManagedCallApproval),
    Found(ManagedCallApproval),
}

/// Text and transcript-clear generation of an outcome notice.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalNoticeInput {
    pub notice_text: String,
    pub clear_generation: i64,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ApprovalDecisionInput {
    pub approval_id: String,
    pub decision: ApprovalDecision,
    /// Required when declining a row carrying a deferred call: the durable
    /// `approval-notice:<id>:declined` written in the decision transaction.
    pub decline_notice: Option<ApprovalNoticeInput>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecideApprovalOutcome {
    Decided {
        /// Rows that transitioned `waiting → decided` in this batch.
        decided: Vec<ManagedCallApproval>,
        /// Current prompt revision when any row changed.
        prompt_revision: Option<i64>,
    },
    ParentUnavailable,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DeferredSettlement {
    Settled,
    /// The row is not (or no longer) `deferred_dispatch_state = 'pending'`.
    NotPending,
    /// The parent is missing, trashed or soft-deleted; discard instead.
    ParentUnavailable,
}

const COLS: &str = "approval_id, parent_session_id, request_id, scope_kind, scope_value, \
    request_fingerprint, agent, purpose_json, summary, reason, preset, state, decision, \
    policy_apply_state, deferred_call_json, deferred_dispatch_state, deferred_call_id, \
    seen_at_ms, expires_at_ms, decided_at_ms, created_at_ms, updated_at_ms";

/// Elapsed rows the expiry sweep retires: `waiting`, and `decided` rows that
/// are pinned neither by a pending pre-admission deferred launch nor by a
/// `Decision::Session` policy widening still awaiting (recovery) apply. None once
/// the calls have moved: the old rows do not change any more.
const ELAPSED: &str = "expires_at_ms <= $2 \
    AND NOT EXISTS (SELECT 1 FROM agent_api_operations WHERE owner_user_id = 'matrix.moved' \
        AND parent_session_id = '' AND operation_id = 'calls') AND (state = 'waiting' \
    OR (state = 'decided' AND COALESCE(deferred_dispatch_state, '') <> 'pending' \
        AND COALESCE(policy_apply_state, '') <> 'pending'))";

#[derive(sqlx::FromRow)]
struct Row {
    approval_id: String,
    parent_session_id: String,
    request_id: String,
    scope_kind: String,
    scope_value: String,
    request_fingerprint: String,
    agent: String,
    purpose_json: String,
    summary: String,
    reason: String,
    preset: Option<String>,
    state: String,
    decision: Option<String>,
    policy_apply_state: Option<String>,
    deferred_call_json: Option<String>,
    deferred_dispatch_state: Option<String>,
    deferred_call_id: Option<String>,
    seen_at_ms: Option<i64>,
    expires_at_ms: i64,
    decided_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Row {
    fn decode(self) -> Result<ManagedCallApproval> {
        Ok(ManagedCallApproval {
            approval_id: self.approval_id,
            parent_session_id: self.parent_session_id,
            request_id: self.request_id,
            scope_kind: ApprovalScopeKind::parse(&self.scope_kind)?,
            scope_value: self.scope_value,
            request_fingerprint: self.request_fingerprint,
            agent: self.agent,
            purpose_json: self.purpose_json,
            summary: self.summary,
            reason: self.reason,
            preset: self.preset,
            state: ApprovalState::parse(&self.state)?,
            decision: self
                .decision
                .as_deref()
                .map(ApprovalDecision::parse)
                .transpose()?,
            policy_apply_state: self
                .policy_apply_state
                .as_deref()
                .map(PolicyApplyState::parse)
                .transpose()?,
            deferred_call_json: self.deferred_call_json,
            deferred_dispatch_state: self
                .deferred_dispatch_state
                .as_deref()
                .map(DeferredDispatchState::parse)
                .transpose()?,
            deferred_call_id: self.deferred_call_id,
            seen_at_ms: self.seen_at_ms,
            expires_at_ms: self.expires_at_ms,
            decided_at_ms: self.decided_at_ms,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
        })
    }
}

fn decode_all(rows: Vec<Row>) -> Result<Vec<ManagedCallApproval>> {
    rows.into_iter().map(Row::decode).collect()
}

/// Every approval, and the prompt revision of each parent, sorted.
pub(super) async fn everything(
    db: &SqliteStorage,
) -> Result<(Vec<ManagedCallApproval>, Vec<(String, i64)>)> {
    let sql = format!("SELECT {COLS} FROM managed_call_approvals ORDER BY approval_id");
    let rows = sql::query_as::<_, Row>(&sql).fetch_all(&db.pool).await?;
    let revisions = sql::query_as(
        "SELECT parent_session_id, prompt_revision FROM managed_call_approval_revisions \
         ORDER BY 1",
    );
    Ok((decode_all(rows)?, revisions.fetch_all(&db.pool).await?))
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
    /// Admit a `waiting` approval under the parent's session lock.
    pub async fn record_pending_approval(
        &self,
        approval: &NewApproval,
    ) -> Result<RecordApprovalOutcome> {
        ensure!(
            approval.approval_id.starts_with("apr-") && !approval.request_fingerprint.is_empty(),
            "invalid approval identity"
        );
        if self.approvals_moved().await? {
            return self.ask_moved(approval).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, record_pending_approval(approval, false))
    }

    /// [`Self::record_pending_approval`] for a parent that its actor has. An approval
    /// has no lease, but it keeps the session where it is.
    pub async fn record_approval_of_actor(
        &self,
        approval: &NewApproval,
    ) -> Result<RecordApprovalOutcome> {
        if self.approvals_moved().await? {
            return self.record_pending_approval(approval).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, record_pending_approval(approval, true))
    }

    /// The live (`waiting`/`decided`, not elapsed) instance for a key,
    /// verified against `request_fingerprint`. A `decided` row awaiting its
    /// deferred launch never elapses.
    pub async fn check_approval(
        &self,
        parent: &str,
        request_id: &str,
        scope_kind: ApprovalScopeKind,
        scope_value: &str,
        request_fingerprint: &str,
        now_ms: i64,
    ) -> Result<ApprovalLookup> {
        let (of, request) = (parent.to_owned(), request_id.to_owned());
        let scope = scope_value.to_owned();
        let row = from_place!(
            self,
            CallTables,
            dispatch!(
                self,
                live_approval(parent, request_id, scope_kind.code(), scope_value, now_ms)
            ),
            move |db| rows::live(db, &of, &request, (scope_kind, &scope), now_ms)
        )?;
        Ok(match row {
            None => ApprovalLookup::Missing,
            Some(row) if row.request_fingerprint == request_fingerprint => {
                ApprovalLookup::Found(row)
            }
            Some(row) => ApprovalLookup::Conflict(row),
        })
    }

    /// One approval by id.
    pub async fn managed_call_approval(
        &self,
        parent: &str,
        approval_id: &str,
    ) -> Result<Option<ManagedCallApproval>> {
        let of = (parent.to_owned(), approval_id.to_owned());
        from_place!(
            self,
            CallTables,
            dispatch!(self, approval_by_id(parent, approval_id)),
            move |db| rows::one(db, &of.0, &of.1)
        )
    }

    /// Current prompt revision of a parent's approval set (0 when none).
    pub async fn approval_prompt_revision(&self, parent: &str) -> Result<i64> {
        let of = parent.to_owned();
        from_place!(
            self,
            CallTables,
            dispatch!(self, approval_prompt_revision(parent)),
            move |db| rows::revision(db, &of)
        )
    }

    /// Decide a batch of `waiting` approvals of one parent atomically:
    /// `Session` on a policy row persists `policy_apply_state = 'pending'`;
    /// an approved deferred call becomes `deferred_dispatch_state =
    /// 'pending'`; a declined deferred call writes its
    /// `approval-notice:<id>:declined` and becomes `notified`. Decided rows
    /// expire `decided_ttl_ms` later unless pinned by a pending launch.
    pub async fn decide_approval_batch(
        &self,
        parent: &str,
        decisions: &[ApprovalDecisionInput],
        decided_ttl_ms: i64,
        now_ms: i64,
    ) -> Result<DecideApprovalOutcome> {
        if self.approvals_moved().await? {
            return self
                .decide_moved(parent, decisions, decided_ttl_ms, now_ms)
                .await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(
            self,
            decide_approval_batch(parent, decisions, decided_ttl_ms, now_ms)
        )
    }

    /// Record the owner having seen a waiting approval.
    pub async fn mark_approval_seen(
        &self,
        parent: &str,
        approval_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if self.approvals_moved().await? {
            let step = Step::Seen {
                approval: approval_id.into(),
            };
            return self.change_moved(parent, false, now_ms, step).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, mark_approval_seen(parent, approval_id, now_ms))
    }

    /// Consume the exact decided, unexpired `(approval_id,
    /// request_fingerprint)` instance by an admitted call, under the parent's
    /// session lock (refused when the parent is trashed or deleted).
    pub async fn mark_approval_admitted(
        &self,
        parent: &str,
        approval_id: &str,
        request_fingerprint: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if self.approvals_moved().await? {
            let step = Step::Admitted {
                approval: approval_id.into(),
                fingerprint: request_fingerprint.into(),
            };
            return self.change_moved(parent, true, now_ms, step).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(
            self,
            mark_approval_admitted(parent, approval_id, request_fingerprint, now_ms)
        )
    }

    /// Record that a `Decision::Session` widening reached the settings store.
    pub async fn mark_approval_policy_applied(
        &self,
        parent: &str,
        approval_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if self.approvals_moved().await? {
            let step = Step::PolicyApplied {
                approval: approval_id.into(),
            };
            return self.change_moved(parent, false, now_ms, step).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(
            self,
            mark_approval_policy_applied(parent, approval_id, now_ms)
        )
    }

    /// The deferred call started: `admitted / dispatched` with its call id.
    /// Settles only the exact `(approval_id, request_fingerprint)` instance
    /// and only when `call_id` is the parent's managed call admitted for the
    /// approval's `request_id`.
    pub async fn settle_deferred_approval_dispatched(
        &self,
        parent: &str,
        approval_id: &str,
        request_fingerprint: &str,
        call_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if self.approvals_moved().await? {
            let step = Step::Dispatched {
                approval: approval_id.into(),
                fingerprint: request_fingerprint.into(),
                call: call_id.into(),
            };
            return self.change_moved(parent, false, now_ms, step).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(
            self,
            settle_deferred_dispatched(parent, approval_id, request_fingerprint, call_id, now_ms)
        )
    }

    /// The deferred call failed terminally before start: atomically write
    /// `approval-notice:<id>:failed` and mark the launch `notified`.
    pub async fn settle_deferred_approval_failed(
        &self,
        parent: &str,
        approval_id: &str,
        notice: &ApprovalNoticeInput,
        now_ms: i64,
    ) -> Result<DeferredSettlement> {
        if self.approvals_moved().await? {
            return self.fail_moved(parent, approval_id, notice, now_ms).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        let outcome = ApprovalNoticeOutcome::Failed;
        dispatch!(
            self,
            settle_deferred(parent, approval_id, outcome, notice, now_ms)
        )
    }

    /// A person takes back an approval whose call was not admitted yet. It counts as
    /// declined then.
    ///
    /// # Errors
    /// Nobody knows whether it was taken back. Asking again tells it.
    pub async fn withdraw_deferred_approval(
        &self,
        parent: &str,
        approval_id: &str,
        notice: &ApprovalNoticeInput,
        now_ms: i64,
    ) -> Result<DeferredSettlement> {
        if self.approvals_moved().await? {
            return self
                .withdraw_moved(parent, approval_id, notice, now_ms)
                .await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        let outcome = ApprovalNoticeOutcome::Declined;
        dispatch!(
            self,
            settle_deferred(parent, approval_id, outcome, notice, now_ms)
        )
    }

    /// Whether an approval waits for a person or for its launch.
    pub async fn has_open_approval(&self, session: &str) -> Result<bool> {
        const OPEN: &str = concat!(
            "SELECT EXISTS(SELECT 1 FROM managed_call_approvals \
             WHERE parent_session_id = $1 AND ",
            open_row!(),
            ")"
        );
        let stay = self.stay::<CallTables>().await?;
        if let Some(home) = stay.home() {
            let session = session.to_owned();
            let open = move |db: &_| rows::any_open(db, &session);
            return home.read::<CallTables, _>(open).await;
        }
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query_scalar(OPEN)
                    .bind(session)
                    .fetch_one(&db.pool)
                    .await?
            }
            StorageBackend::Sqlite(db) => {
                sql::query_scalar(OPEN)
                    .bind(session)
                    .fetch_one(&db.pool)
                    .await?
            }
        })
    }

    /// The parent is about to be deleted for good. Nobody answers its approvals any
    /// more, and none of them can start a call after this. Says which ones it took back.
    ///
    /// # Errors
    /// Nobody knows whether they were taken back. Asking again takes back what is left.
    pub async fn withdraw_approvals_of_deleted(
        &self,
        parent: &str,
        now_ms: i64,
    ) -> Result<Vec<String>> {
        if self.approvals_moved().await? {
            return self.withdraw_all_moved(parent, now_ms).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, withdraw_approvals_of_deleted(parent, now_ms))
    }

    /// Drop a pending deferred launch whose parent is gone, closing or
    /// trashed (`discarded`, no notice).
    pub async fn discard_deferred_approval(
        &self,
        parent: &str,
        approval_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        if self.approvals_moved().await? {
            let step = Step::Discard {
                approval: approval_id.into(),
            };
            return self.change_moved(parent, false, now_ms, step).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, discard_deferred(parent, approval_id, now_ms))
    }

    /// Expire every elapsed approval under canonical sorted session locks.
    /// Returns the parents whose prompt revision advanced.
    pub async fn expire_approvals(&self, now_ms: i64) -> Result<Vec<String>> {
        if self.approvals_moved().await? {
            return self.expire_moved(now_ms).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, expire_approvals(now_ms))
    }

    /// Rows startup recovery rehydrates: live `waiting`/`decided` rows, every
    /// pending pre-admission launch and every pending session-policy apply.
    pub async fn load_recoverable_approvals(
        &self,
        now_ms: i64,
    ) -> Result<Vec<ManagedCallApproval>> {
        from_place!(
            self,
            CallTables,
            dispatch!(self, load_recoverable_approvals(now_ms)),
            move |db| rows::recoverable(db, now_ms)
        )
    }

    /// Delete terminal rows last updated before `before_ms` that no longer
    /// pin recovery and have no unsettled outcome notice.
    pub async fn prune_terminal_approvals(&self, before_ms: i64) -> Result<u64> {
        if self.approvals_moved().await? {
            return self.prune_moved(before_ms).await;
        }
        let _here = self.change_in_main::<CallTables>().await?;
        dispatch!(self, prune_terminal_approvals(before_ms))
    }
}

/// `$1` still allows the launch of the call `$3` of the parent `$2`.
pub(super) const STANDS: &str = "SELECT EXISTS(SELECT 1 FROM managed_call_approvals \
     WHERE approval_id = $1 AND parent_session_id = $2 AND request_id = $3 \
       AND state = 'decided' AND decision <> 'decline' AND deferred_dispatch_state = 'pending')";

/// The refusal of a launch whose approval does not stand any more.
pub const WITHDRAWN: &str = "approval_withdrawn";

macro_rules! approvals_impl {
    (
        $backend:ty,
        $db:ty,
        $begin:literal,
        $for_update:literal,
        $deleted:literal,
        $max_fn:literal,
        $expire_locked:ident
    ) => {
        /// Expire elapsed approvals of sessions the caller already locked in
        /// canonical order, bumping each affected parent's prompt revision.
        pub(in crate::store) async fn $expire_locked(
            tx: &mut sqlx::Transaction<'_, $db>,
            parents: &[String],
            now_ms: i64,
        ) -> Result<Vec<String>> {
            let sql = format!(
                "UPDATE managed_call_approvals \
                 SET state = 'expired', updated_at_ms = {}(updated_at_ms + 1, $2) \
                 WHERE parent_session_id = $1 AND {ELAPSED}",
                $max_fn
            );
            let probe = format!(
                "SELECT COUNT(*) FROM managed_call_approvals WHERE parent_session_id = $1 AND {ELAPSED}"
            );
            let mut elapsed = Vec::new();
            for parent in parents {
                let count: i64 = sql::query_scalar(&probe)
                    .bind(parent)
                    .bind(now_ms)
                    .fetch_one(&mut **tx)
                    .await?;
                if count > 0 {
                    elapsed.push(parent.clone());
                }
            }
            // Canonical order: every revision row before any approval row.
            for parent in &elapsed {
                <$backend>::lock_revision(tx, parent).await?;
            }
            let mut changed = Vec::new();
            for parent in elapsed {
                let expired = sql::query(&sql)
                    .bind(&parent)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?
                    .rows_affected();
                if expired > 0 {
                    <$backend>::bump_revision(tx, &parent).await?;
                    changed.push(parent);
                }
            }
            Ok(changed)
        }

        impl $backend {
            /// Canonical first two lock steps of every approval write: the
            /// parent `sessions` row (which must admit work when
            /// `require_available`, and otherwise only exist), then its
            /// `managed_call_approval_revisions` row.
            async fn lock_parent_and_revision(
                tx: &mut sqlx::Transaction<'_, $db>,
                parent: &str,
                require_available: bool,
            ) -> Result<bool> {
                let live: Option<i64> = sql::query_scalar(concat!(
                    "SELECT CAST(CASE WHEN trashed_at_ms IS NULL AND ", $deleted,
                    " IS NULL THEN 1 ELSE 0 END AS BIGINT) FROM sessions WHERE id = $1", $for_update
                ))
                .bind(parent)
                .fetch_optional(&mut **tx)
                .await?;
                let admitted = live.is_some_and(|live| live == 1 || !require_available);
                if admitted {
                    Self::lock_revision(tx, parent).await?;
                }
                Ok(admitted)
            }

            /// The same question about a parent whose approvals have moved.
            async fn parent_takes(&self, parent: &str, new_work: bool) -> Result<bool> {
                let live: Option<i64> = sql::query_scalar(concat!(
                    "SELECT CAST(CASE WHEN trashed_at_ms IS NULL AND ", $deleted,
                    " IS NULL THEN 1 ELSE 0 END AS BIGINT) FROM sessions WHERE id = $1"
                ))
                .bind(parent)
                .fetch_optional(&self.pool)
                .await?;
                Ok(live.is_some_and(|live| live == 1 || !new_work))
            }

            async fn lock_revision(
                tx: &mut sqlx::Transaction<'_, $db>,
                parent: &str,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO managed_call_approval_revisions (parent_session_id, prompt_revision) \
                     VALUES ($1, 0) ON CONFLICT (parent_session_id) DO UPDATE \
                     SET prompt_revision = managed_call_approval_revisions.prompt_revision",
                )
                .bind(parent)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            async fn bump_revision(
                tx: &mut sqlx::Transaction<'_, $db>,
                parent: &str,
            ) -> Result<i64> {
                Ok(sql::query_scalar(
                    "INSERT INTO managed_call_approval_revisions (parent_session_id, prompt_revision) \
                     VALUES ($1, 1) ON CONFLICT (parent_session_id) DO UPDATE \
                     SET prompt_revision = managed_call_approval_revisions.prompt_revision + 1 \
                     RETURNING prompt_revision",
                )
                .bind(parent)
                .fetch_one(&mut **tx)
                .await?)
            }

            async fn insert_approval_notice(
                tx: &mut sqlx::Transaction<'_, $db>,
                approval: &ManagedCallApproval,
                outcome: ApprovalNoticeOutcome,
                notice: &ApprovalNoticeInput,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO approval_notices \
                     (completion_id, approval_id, parent_session_id, outcome, clear_generation, \
                      state, notice_text, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, 'enqueued', $6, $7, $7) \
                     ON CONFLICT (completion_id) DO NOTHING",
                )
                .bind(approval_notice_completion_id(&approval.approval_id, outcome))
                .bind(&approval.approval_id)
                .bind(&approval.parent_session_id)
                .bind(outcome.code())
                .bind(notice.clear_generation)
                .bind(&notice.notice_text)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            async fn live_row_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                approval: &NewApproval,
            ) -> Result<Option<ManagedCallApproval>> {
                let sql = format!(
                    "SELECT {COLS} FROM managed_call_approvals \
                     WHERE parent_session_id = $1 AND request_id = $2 AND scope_kind = $3 \
                       AND scope_value = $4 AND state IN ('waiting', 'decided')"
                );
                sql::query_as::<_, Row>(&sql)
                    .bind(&approval.parent_session_id)
                    .bind(&approval.request_id)
                    .bind(approval.scope_kind.code())
                    .bind(&approval.scope_value)
                    .fetch_optional(&mut **tx)
                    .await?
                    .map(Row::decode)
                    .transpose()
            }

            async fn record_pending_approval(
                &self,
                approval: &NewApproval,
                of_actor: bool,
            ) -> Result<RecordApprovalOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "approvals::record").await?;
                let parent = &approval.parent_session_id;
                if !Self::lock_parent_and_revision(&mut tx, parent, true).await? {
                    sql::rollback(tx).await?;
                    return Ok(RecordApprovalOutcome::ParentUnavailable);
                }
                $expire_locked(&mut tx, std::slice::from_ref(parent), approval.now_ms).await?;
                if let Some(existing) = Self::live_row_tx(&mut tx, approval).await? {
                    sql::commit(tx).await?;
                    return Ok(if existing.request_fingerprint == approval.request_fingerprint {
                        RecordApprovalOutcome::Existing(existing)
                    } else {
                        RecordApprovalOutcome::Conflict(existing)
                    });
                }
                let pass = Self::pass_fence(&mut tx, parent, of_actor).await?;
                if matches!(pass, Pass::Refused) {
                    sql::commit(tx).await?;
                    return Ok(RecordApprovalOutcome::ParentHasMoved);
                }
                let sql = format!(
                    "INSERT INTO managed_call_approvals \
                     (approval_id, parent_session_id, request_id, scope_kind, scope_value, \
                      request_fingerprint, agent, purpose_json, summary, reason, preset, state, \
                      deferred_call_json, expires_at_ms, created_at_ms, updated_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, 'waiting', $12, $13, $14, $14) \
                     RETURNING {COLS}"
                );
                let row = sql::query_as::<_, Row>(&sql)
                    .bind(&approval.approval_id)
                    .bind(parent)
                    .bind(&approval.request_id)
                    .bind(approval.scope_kind.code())
                    .bind(&approval.scope_value)
                    .bind(&approval.request_fingerprint)
                    .bind(&approval.agent)
                    .bind(&approval.purpose_json)
                    .bind(&approval.summary)
                    .bind(&approval.reason)
                    .bind(approval.preset.as_deref())
                    .bind(approval.deferred_call_json.as_deref())
                    .bind(approval.expires_at_ms)
                    .bind(approval.now_ms)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                Self::fence_again(&mut tx, parent, pass).await?;
                let prompt_revision = Self::bump_revision(&mut tx, parent).await?;
                sql::commit(tx).await?;
                Ok(RecordApprovalOutcome::Recorded {
                    approval: row,
                    prompt_revision,
                })
            }

            async fn live_approval(
                &self,
                parent: &str,
                request_id: &str,
                scope_kind: &str,
                scope_value: &str,
                now_ms: i64,
            ) -> Result<Option<ManagedCallApproval>> {
                let sql = format!(
                    "SELECT {COLS} FROM managed_call_approvals \
                     WHERE parent_session_id = $1 AND request_id = $2 AND scope_kind = $3 \
                       AND scope_value = $4 AND state IN ('waiting', 'decided') \
                       AND (expires_at_ms > $5 OR deferred_dispatch_state = 'pending' \
                            OR policy_apply_state = 'pending')"
                );
                sql::query_as::<_, Row>(&sql)
                    .bind(parent)
                    .bind(request_id)
                    .bind(scope_kind)
                    .bind(scope_value)
                    .bind(now_ms)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(Row::decode)
                    .transpose()
            }

            async fn approval_by_id(
                &self,
                parent: &str,
                approval_id: &str,
            ) -> Result<Option<ManagedCallApproval>> {
                let sql = format!(
                    "SELECT {COLS} FROM managed_call_approvals \
                     WHERE parent_session_id = $1 AND approval_id = $2"
                );
                sql::query_as::<_, Row>(&sql)
                    .bind(parent)
                    .bind(approval_id)
                    .fetch_optional(&self.pool)
                    .await?
                    .map(Row::decode)
                    .transpose()
            }

            async fn approval_prompt_revision(&self, parent: &str) -> Result<i64> {
                let revision: Option<i64> = sql::query_scalar(
                    "SELECT prompt_revision FROM managed_call_approval_revisions \
                     WHERE parent_session_id = $1",
                )
                .bind(parent)
                .fetch_optional(&self.pool)
                .await?;
                Ok(revision.unwrap_or(0))
            }

            async fn decide_approval_batch(
                &self,
                parent: &str,
                decisions: &[ApprovalDecisionInput],
                decided_ttl_ms: i64,
                now_ms: i64,
            ) -> Result<DecideApprovalOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "approvals::decide").await?;
                if !Self::lock_parent_and_revision(&mut tx, parent, true).await? {
                    sql::rollback(tx).await?;
                    return Ok(DecideApprovalOutcome::ParentUnavailable);
                }
                let mut changed =
                    !$expire_locked(&mut tx, &[parent.to_owned()], now_ms).await?.is_empty();
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET state = 'decided', decision = $3, decided_at_ms = $4, \
                         expires_at_ms = $5, updated_at_ms = {}(updated_at_ms + 1, $4), \
                         policy_apply_state = CASE \
                             WHEN $3 = 'session' AND scope_kind = 'policy' THEN 'pending' ELSE NULL END, \
                         deferred_dispatch_state = CASE \
                             WHEN deferred_call_json IS NULL THEN NULL \
                             WHEN $3 = 'decline' THEN 'notified' ELSE 'pending' END \
                     WHERE parent_session_id = $1 AND approval_id = $2 AND state = 'waiting' \
                     RETURNING {COLS}",
                    $max_fn
                );
                let mut decided = Vec::new();
                let mut decline_notices = Vec::new();
                for input in decisions {
                    let Some(row) = sql::query_as::<_, Row>(&sql)
                        .bind(parent)
                        .bind(&input.approval_id)
                        .bind(input.decision.code())
                        .bind(now_ms)
                        .bind(now_ms.saturating_add(decided_ttl_ms))
                        .fetch_optional(&mut *tx)
                        .await?
                    else {
                        continue;
                    };
                    let row = row.decode()?;
                    if row.deferred_dispatch_state == Some(DeferredDispatchState::Notified) {
                        let Some(notice) = input.decline_notice.as_ref() else {
                            sql::rollback(tx).await?;
                            bail!("declining a deferred call requires its outcome notice");
                        };
                        decline_notices.push((decided.len(), notice));
                    }
                    decided.push(row);
                }
                for (index, notice) in decline_notices {
                    Self::insert_approval_notice(
                        &mut tx,
                        &decided[index],
                        ApprovalNoticeOutcome::Declined,
                        notice,
                        now_ms,
                    )
                    .await?;
                }
                changed |= !decided.is_empty();
                let prompt_revision = if changed {
                    Some(Self::bump_revision(&mut tx, parent).await?)
                } else {
                    None
                };
                sql::commit(tx).await?;
                Ok(DecideApprovalOutcome::Decided {
                    decided,
                    prompt_revision,
                })
            }

            async fn mark_approval_seen(
                &self,
                parent: &str,
                approval_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                self.locked_update(
                    parent,
                    false,
                    false,
                    "UPDATE managed_call_approvals SET seen_at_ms = COALESCE(seen_at_ms, $3) \
                     WHERE parent_session_id = $1 AND approval_id = $2 AND state = 'waiting'",
                    &[approval_id],
                    now_ms,
                )
                .await
            }

            /// Run one conditional approval UPDATE under the canonical
            /// parent → revision locks, bumping the revision when it applied.
            async fn locked_update(
                &self,
                parent: &str,
                require_available: bool,
                bump: bool,
                sql: &str,
                binds: &[&str],
                now_ms: i64,
            ) -> Result<bool> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "approvals::locked_update").await?;
                if !Self::lock_parent_and_revision(&mut tx, parent, require_available).await? {
                    sql::rollback(tx).await?;
                    return Ok(false);
                }
                let mut query = sql::query(sql).bind(parent);
                for value in binds {
                    query = query.bind(*value);
                }
                let applied = query.bind(now_ms).execute(&mut *tx).await?.rows_affected() == 1;
                if applied && bump {
                    Self::bump_revision(&mut tx, parent).await?;
                }
                sql::commit(tx).await?;
                Ok(applied)
            }

            async fn mark_approval_admitted(
                &self,
                parent: &str,
                approval_id: &str,
                request_fingerprint: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET state = 'admitted', updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE parent_session_id = $1 AND approval_id = $2 \
                       AND request_fingerprint = $3 AND state = 'decided' \
                       AND decision IN ('once', 'session') AND deferred_dispatch_state IS NULL \
                       AND expires_at_ms > $4",
                    $max_fn
                );
                self.locked_update(
                    parent,
                    true,
                    true,
                    &sql,
                    &[approval_id, request_fingerprint],
                    now_ms,
                )
                .await
            }

            async fn mark_approval_policy_applied(
                &self,
                parent: &str,
                approval_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET policy_apply_state = 'applied', updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND approval_id = $2 \
                       AND policy_apply_state = 'pending'",
                    $max_fn
                );
                self.locked_update(
                    parent,
                    false,
                    false,
                    &sql,
                    &[approval_id],
                    now_ms,
                )
                .await
            }

            async fn settle_deferred_dispatched(
                &self,
                parent: &str,
                approval_id: &str,
                request_fingerprint: &str,
                call_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET state = 'admitted', deferred_dispatch_state = 'dispatched', \
                         deferred_call_id = $4, updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE parent_session_id = $1 AND approval_id = $2 \
                       AND request_fingerprint = $3 \
                       AND state = 'decided' AND deferred_dispatch_state = 'pending' \
                       AND EXISTS (SELECT 1 FROM managed_agent_calls AS c \
                           WHERE c.call_id = $4 AND c.parent_session_id = $1 \
                             AND c.request_id = managed_call_approvals.request_id)",
                    $max_fn
                );
                self.locked_update(
                    parent,
                    false,
                    true,
                    &sql,
                    &[approval_id, request_fingerprint, call_id],
                    now_ms,
                )
                .await
            }

            async fn settle_deferred(
                &self,
                parent: &str,
                approval_id: &str,
                outcome: ApprovalNoticeOutcome,
                notice: &ApprovalNoticeInput,
                now_ms: i64,
            ) -> Result<DeferredSettlement> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "approvals::settle_failed").await?;
                if !Self::lock_parent_and_revision(&mut tx, parent, true).await? {
                    sql::rollback(tx).await?;
                    return Ok(DeferredSettlement::ParentUnavailable);
                }
                let (set, unless) = match outcome {
                    ApprovalNoticeOutcome::Failed => ("state = 'admitted'", ""),
                    ApprovalNoticeOutcome::Declined => (
                        "decision = 'decline'",
                        " AND NOT EXISTS (SELECT 1 FROM managed_agent_calls AS c \
                          WHERE c.parent_session_id = $1 \
                            AND c.request_id = managed_call_approvals.request_id)",
                    ),
                };
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET {set}, deferred_dispatch_state = 'notified', \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND approval_id = $2 \
                       AND state = 'decided' AND deferred_dispatch_state = 'pending'{unless} \
                     RETURNING {COLS}",
                    $max_fn
                );
                let Some(row) = sql::query_as::<_, Row>(&sql)
                    .bind(parent)
                    .bind(approval_id)
                    .bind(now_ms)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::rollback(tx).await?;
                    return Ok(DeferredSettlement::NotPending);
                };
                let row = row.decode()?;
                Self::insert_approval_notice(
                    &mut tx,
                    &row,
                    outcome,
                    notice,
                    now_ms,
                )
                .await?;
                Self::bump_revision(&mut tx, parent).await?;
                sql::commit(tx).await?;
                Ok(DeferredSettlement::Settled)
            }

            async fn discard_deferred(
                &self,
                parent: &str,
                approval_id: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET state = 'discarded', deferred_dispatch_state = 'discarded', \
                         updated_at_ms = {}(updated_at_ms + 1, $3) \
                     WHERE parent_session_id = $1 AND approval_id = $2 \
                       AND state = 'decided' AND deferred_dispatch_state = 'pending'",
                    $max_fn
                );
                self.locked_update(
                    parent,
                    false,
                    true,
                    &sql,
                    &[approval_id],
                    now_ms,
                )
                .await
            }

            async fn withdraw_approvals_of_deleted(
                &self,
                parent: &str,
                now_ms: i64,
            ) -> Result<Vec<String>> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "approvals::withdraw").await?;
                if !Self::lock_parent_and_revision(&mut tx, parent, false).await? {
                    sql::rollback(tx).await?;
                    return Ok(Vec::new());
                }
                let sql = format!(
                    "UPDATE managed_call_approvals \
                     SET state = 'discarded', deferred_dispatch_state = CASE \
                             WHEN deferred_call_json IS NULL THEN NULL ELSE 'discarded' END, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE parent_session_id = $1 AND {} RETURNING approval_id",
                    $max_fn,
                    open_row!()
                );
                let withdrawn: Vec<String> = sql::query_scalar(&sql)
                    .bind(parent)
                    .bind(now_ms)
                    .fetch_all(&mut *tx)
                    .await?;
                if !withdrawn.is_empty() {
                    Self::bump_revision(&mut tx, parent).await?;
                }
                sql::commit(tx).await?;
                Ok(withdrawn)
            }

            async fn expire_approvals(&self, now_ms: i64) -> Result<Vec<String>> {
                let candidates_sql = format!(
                    "SELECT DISTINCT parent_session_id FROM managed_call_approvals \
                     WHERE {} ORDER BY parent_session_id",
                    ELAPSED.replace("$2", "$1")
                );
                let mut parents: Vec<String> = sql::query_scalar(&candidates_sql)
                    .bind(now_ms)
                    .fetch_all(&self.pool)
                    .await?;
                if parents.is_empty() {
                    return Ok(parents);
                }
                parents.sort_unstable();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "approvals::expire").await?;
                for parent in &parents {
                    sql::query(concat!("SELECT id FROM sessions WHERE id = $1", $for_update))
                        .bind(parent)
                        .fetch_optional(&mut *tx)
                        .await?;
                }
                let changed = $expire_locked(&mut tx, &parents, now_ms).await?;
                sql::commit(tx).await?;
                Ok(changed)
            }

            async fn load_recoverable_approvals(
                &self,
                now_ms: i64,
            ) -> Result<Vec<ManagedCallApproval>> {
                let sql = format!(
                    "SELECT {COLS} FROM managed_call_approvals \
                     WHERE (state IN ('waiting', 'decided') AND expires_at_ms > $1) \
                        OR deferred_dispatch_state = 'pending' \
                        OR policy_apply_state = 'pending' \
                     ORDER BY parent_session_id, created_at_ms, approval_id"
                );
                decode_all(
                    sql::query_as::<_, Row>(&sql)
                        .bind(now_ms)
                        .fetch_all(&self.pool)
                        .await?,
                )
            }

            async fn prune_terminal_approvals(&self, before_ms: i64) -> Result<u64> {
                let mut parents: Vec<String> = sql::query_scalar(
                    "SELECT DISTINCT parent_session_id FROM managed_call_approvals \
                     WHERE state IN ('admitted', 'expired', 'discarded') \
                       AND updated_at_ms < $1 \
                       AND COALESCE(policy_apply_state, '') <> 'pending' \
                       AND COALESCE(deferred_dispatch_state, '') <> 'pending'",
                )
                .bind(before_ms)
                .fetch_all(&self.pool)
                .await?;
                if parents.is_empty() {
                    return Ok(0);
                }
                parents.sort_unstable();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "approvals::prune").await?;
                let mut locked = Vec::with_capacity(parents.len());
                for parent in &parents {
                    if Self::lock_parent_and_revision(&mut tx, parent, false).await? {
                        locked.push(parent);
                    }
                }
                let mut deleted = 0u64;
                for parent in locked {
                    deleted += sql::query(
                        "DELETE FROM managed_call_approvals \
                         WHERE parent_session_id = $1 \
                           AND state IN ('admitted', 'expired', 'discarded') \
                           AND updated_at_ms < $2 \
                           AND COALESCE(policy_apply_state, '') <> 'pending' \
                           AND COALESCE(deferred_dispatch_state, '') <> 'pending' \
                           AND NOT EXISTS (SELECT 1 FROM approval_notices AS n \
                               WHERE n.approval_id = managed_call_approvals.approval_id \
                                 AND (n.state IN ('enqueued', 'accepted') \
                                      OR (n.state = 'unknown' AND n.reason = 'dispatch_unconfirmed') \
                                      OR (n.state = 'unknown' \
                                          AND n.reason IN ('worker_stopped', 'turn_unconfirmed') \
                                          AND n.echo_seq IS NOT NULL)))",
                    )
                    .bind(parent)
                    .bind(before_ms)
                    .execute(&mut *tx)
                    .await?
                    .rows_affected();
                }
                sql::commit(tx).await?;
                Ok(deleted)
            }
        }
    };
}

approvals_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    " FOR UPDATE",
    "deleted_at",
    "GREATEST",
    expire_approvals_for_locked_pg
);

approvals_impl!(
    SqliteStorage,
    sqlx::Sqlite,
    "BEGIN IMMEDIATE",
    "",
    "deleted_at_ms",
    "MAX",
    expire_approvals_for_locked_sqlite
);
