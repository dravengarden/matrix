//! The accounts' known quota holds: they decide a dispatch while
//! `accounts.quota_holds` is on, and each change of them is repeated by the
//! Provider Pack's actor. The actor is only a durable copy: nothing here waits
//! for it, and an account without known holds follows its durable limit.
use super::*;
use policy::quota_hold::{self, Change, KnownHolds, QuotaHolds};
use tokio::sync::mpsc;

/// Changes the actor may lag behind. A dropped one is no loss of evidence:
/// each carries the holds it started from.
const PENDING_CHANGES: usize = 256;

/// The changes of the known holds in order, once per Controller.
pub fn quota_changes(state: &AppState) -> Option<mpsc::Receiver<Change>> {
    let (sender, receiver) = mpsc::channel(PENDING_CHANGES);
    state.account_controls.quota_changes.set(sender).ok()?;
    Some(receiver)
}

/// Accounts whose actor may know holds their durable record does not name.
pub async fn quota_accounts(state: &Arc<AppState>) -> Vec<String> {
    let Some(controls) = of(state) else {
        return Vec::new();
    };
    if controls.refresh().await.is_err() {
        return Vec::new();
    }
    let records = controls.cache.controls.read();
    records
        .values()
        .filter(|control| matches!(control.state, AccountState::Ok | AccountState::RateLimited))
        .map(|control| control.account_id.clone())
        .collect()
}

pub fn restore_quota_holds(
    state: &AppState,
    account: &str,
    holds: QuotaHolds,
    revision: i64,
) -> bool {
    state
        .account_controls
        .restore_quota_holds(account, holds, revision)
}

impl Cache {
    pub(super) fn restore_quota_holds(
        &self,
        account: &str,
        holds: QuotaHolds,
        revision: i64,
    ) -> bool {
        let mut known = self.quota_holds.lock();
        self.control(account)
            .is_some_and(|control| known.restore(account, &control, holds, revision))
    }

    /// Run `read` on the holds that decide for `account` under `control`, if
    /// they are known. Until the records are loaded an absent one proves
    /// nothing, so only holds already known count.
    pub(super) fn with_quota_holds<T>(
        &self,
        account: &str,
        control: Option<&Control>,
        read: impl FnOnce(&mut KnownHolds, &QuotaHolds) -> T,
    ) -> Option<T> {
        let mut known = self.quota_holds.lock();
        if !self.loaded.load(Ordering::Acquire) && known.holds(account).is_none() {
            return None;
        }
        let holds = known.current(account, control)?.clone();
        Some(read(&mut known, &holds))
    }
}

/// Ends a record write for the account's holds, also when it was abandoned.
pub(super) struct QuotaWrite {
    cache: Arc<Cache>,
    account: String,
}

impl Drop for QuotaWrite {
    fn drop(&mut self) {
        self.cache.quota_holds.lock().end_write(&self.account);
    }
}

impl Controls {
    /// Sent under the holds' lock, so the actor sees changes in order.
    pub(super) fn change_quota_holds(
        &self,
        change: impl FnOnce(&mut KnownHolds) -> Option<Change>,
    ) {
        let mut known = self.cache.quota_holds.lock();
        if let (Some(change), Some(changes)) = (change(&mut known), self.cache.quota_changes.get())
        {
            let _ = changes.try_send(change);
        }
    }

    /// Start a write of `account`'s record, under the writer lock. The holds
    /// known before it keep deciding until the returned guard is dropped, so
    /// no reader sees the new record without them. Without the current record
    /// they may have missed a write and are forgotten.
    pub(super) async fn begin_quota_write(&self, account: &str) -> QuotaWrite {
        if !self.cache.loaded.load(Ordering::Acquire) {
            let _ = self.refresh().await;
        }
        let mut known = self.cache.quota_holds.lock();
        if self.cache.loaded.load(Ordering::Acquire) {
            known.begin_write(account, self.cache.control(account).as_ref());
        } else {
            known.forget(account);
        }
        QuotaWrite {
            cache: Arc::clone(&self.cache),
            account: account.to_owned(),
        }
    }

    /// Record a committed rate-limit signal as a hold of its own group, with
    /// the end the durable limit was given.
    pub(super) fn record_quota_refusal(
        &self,
        account: &str,
        transition: &policy::Transition,
        now_ms: i64,
        until_ms: Option<i64>,
    ) {
        if transition.state == AccountState::RateLimited {
            let revision = self.cache.control(account).map_or(0, |c| c.revision);
            let group = policy::rate_limit_scope(&transition.reason);
            self.change_quota_holds(|known| {
                known.record(account, group, now_ms, until_ms, revision)
            });
        }
    }

    /// The gate of one dispatch: by the account's holds when they are known
    /// and enforced, otherwise by its durable limit. Where the two differ is
    /// logged once per control revision.
    pub(super) fn decide_quota(&self, meta: &SessionMeta, input: &GateInput<'_>) -> Gate {
        let account = meta.provider_account_id.as_str();
        let limit = policy::gate(input);
        let decided = self
            .cache
            .with_quota_holds(account, input.control, |known, holds| {
                let compared = input
                    .admitted
                    .then(|| known.compare(account, &meta.id, input, &limit))
                    .flatten();
                (quota_hold::gate(input, holds), compared)
            });
        let Some((held, compared)) = decided else {
            return limit;
        };
        let enforced = self.env.quota_holds_enforced();
        if let Some(compared) = compared {
            tracing::info!(
                account,
                session = %meta.id,
                quota_group = input.quota_group.unwrap_or("unknown"),
                outcome = compared.outcome.as_str(),
                enforced,
                probe_due = compared.probe_due,
                hold_until_ms = compared.held_until_ms,
                limit_reason = input.control.map(|control| control.reason.as_str()),
                limit_until_ms = input.control.and_then(|control| control.until_ms),
                "quota holds compared with the account limit"
            );
        }
        if enforced { held } else { limit }
    }

    pub(super) fn decide_revival(
        &self,
        meta: &SessionMeta,
        admitted: bool,
        control: Option<&Control>,
    ) -> Result<(), String> {
        let now = self.env.now_ms();
        self.enforced_holds(meta.provider_account_id.as_str(), control)
            .map_or_else(
                || policy::revival_allowed(admitted, control, now),
                |holds| quota_hold::revival_allowed(admitted, control, &holds, now),
            )
    }

    /// The holds that decide for `account` now; `None` when its durable limit
    /// does.
    fn enforced_holds(&self, account: &str, control: Option<&Control>) -> Option<QuotaHolds> {
        self.env
            .quota_holds_enforced()
            .then(|| {
                self.cache
                    .with_quota_holds(account, control, |_, holds| holds.clone())
            })
            .flatten()
    }

    /// Whether a hold of `account` still runs.
    pub(super) fn quota_held(&self, account: &str, control: &Control) -> bool {
        self.enforced_holds(account, Some(control))
            .is_some_and(|holds| holds.held_until(None, self.env.now_ms()).is_some())
    }

    /// The limit to write when settling the ended holds a dispatch of `group`
    /// depends on extends one the durable limit does not cover.
    pub(super) fn uncovered_extension(
        &self,
        control: &Control,
        group: Option<&str>,
        limits: Option<&Value>,
        now_ms: i64,
    ) -> Option<(String, Option<i64>)> {
        let mut holds = self.enforced_holds(&control.account_id, Some(control))?;
        let settled = holds.settle_with_usage(group, limits, now_ms);
        quota_hold::uncovered(control, &settled, now_ms)
    }

    /// The running holds that decide for `account`, for the read model;
    /// `null` when its durable limit decides.
    pub(super) fn quota_holds_value(&self, account: &str, control: Option<&Control>) -> Value {
        let now = self.env.now_ms();
        self.enforced_holds(account, control)
            .map_or(Value::Null, |holds| {
                let groups: BTreeMap<_, _> = holds
                    .groups
                    .into_iter()
                    .filter(|(_, until)| *until > now)
                    .collect();
                json!({
                    "groups": groups,
                    "account_wide_until_ms": holds.account_wide.filter(|until| *until > now),
                })
            })
    }
}

/// A structured, non-expired quota hold confirmed by the Controller's account
/// controls or independent quota holds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ConfirmedQuotaHold {
    pub account_id: String,
    pub provider_id: String,
    pub quota_group: Option<String>,
    pub cause_id: String,
    pub cause_epoch: String,
    pub reason: String,
    pub reset_at_ms: Option<i64>,
    pub control_revision: i64,
}

/// Read-only observation of whether a governed session's account has a
/// confirmed quota hold right now. Unknown stays `Unknown`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum QuotaHoldCheck {
    Confirmed(ConfirmedQuotaHold),
    None { control_revision: i64 },
    Unknown,
}

/// Read-only inspection of confirmed account-control quota holds for `meta`.
/// Makes no mutations and no external requests.
pub fn inspect_quota_hold(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    now_ms: i64,
) -> QuotaHoldCheck {
    of(state).map_or(QuotaHoldCheck::Unknown, |controls| {
        controls.inspect_quota_hold(meta, now_ms)
    })
}

/// The same for a session that does not exist yet: `meta` says on which
/// account and release it would run, and `model` which model it would use.
pub fn inspect_new_session_hold(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    model: Option<&str>,
    now_ms: i64,
) -> QuotaHoldCheck {
    of(state).map_or(QuotaHoldCheck::Unknown, |controls| {
        controls.inspect_new_session_hold(meta, model, now_ms)
    })
}

/// Whether `account_id` is in a higher-severity non-quota control state
/// (anything other than `Ok` or `RateLimited`).
pub fn account_is_stopped(state: &Arc<AppState>, account_id: &str) -> bool {
    of(state).is_some_and(|controls| controls.account_is_stopped(account_id))
}

/// Whether `account_id` currently has a unit-stopping control state or active
/// quota hold in the cached account controls.
pub fn account_has_active_issue(state: &Arc<AppState>, account_id: &str, now_ms: i64) -> bool {
    of(state).is_some_and(|controls| controls.account_has_active_issue(account_id, now_ms))
}

impl Controls {
    pub(super) fn inspect_quota_hold(&self, meta: &SessionMeta, now_ms: i64) -> QuotaHoldCheck {
        self.inspect_hold_of(meta, || self.dispatch_group(meta), now_ms)
    }

    pub(super) fn inspect_new_session_hold(
        &self,
        meta: &SessionMeta,
        model: Option<&str>,
        now_ms: i64,
    ) -> QuotaHoldCheck {
        let group = || {
            model
                .filter(|_| !legacy_antigravity(meta))
                .and_then(policy::quota_group)
        };
        self.inspect_hold_of(meta, group, now_ms)
    }

    fn inspect_hold_of(
        &self,
        meta: &SessionMeta,
        group: impl FnOnce() -> Option<&'static str>,
        now_ms: i64,
    ) -> QuotaHoldCheck {
        if !governed(meta) {
            return QuotaHoldCheck::Unknown;
        }
        if !self.cache.loaded.load(Ordering::Acquire) || self.unsettled(meta).is_some() {
            return QuotaHoldCheck::Unknown;
        }
        let account = meta.provider_account_id.as_str();
        let control = self.cache.control(account);
        let revision = control.as_ref().map_or(0, |c| c.revision);
        let holds = self.enforced_holds(account, control.as_ref());
        let Some((scope, until)) =
            policy::outage::held(control.as_ref(), holds.as_ref(), group(), now_ms)
        else {
            return QuotaHoldCheck::None {
                control_revision: revision,
            };
        };
        QuotaHoldCheck::Confirmed(ConfirmedQuotaHold {
            account_id: account.to_owned(),
            provider_id: meta.provider.clone(),
            quota_group: scope.map(str::to_owned),
            cause_id: policy::canonical_outage_cause_id(&meta.provider, account, scope),
            cause_epoch: policy::canonical_outage_epoch(Some(until)),
            reason: policy::rate_limit_wait(scope, until),
            reset_at_ms: Some(until),
            control_revision: revision,
        })
    }

    pub(super) fn account_is_stopped(&self, account_id: &str) -> bool {
        self.cache.loaded.load(Ordering::Acquire)
            && policy::outage::is_stopped(self.cache.control(account_id).as_ref())
    }

    pub(super) fn account_has_active_issue(&self, account_id: &str, now_ms: i64) -> bool {
        self.cache.loaded.load(Ordering::Acquire)
            && self.cache.control(account_id).is_some_and(|control| {
                let held = self.quota_held(account_id, &control);
                policy::outage::has_active_issue(&control, held, now_ms)
            })
    }
}
