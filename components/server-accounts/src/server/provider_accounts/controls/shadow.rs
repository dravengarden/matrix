//! Reports where independent quota holds would decide a dispatch differently
//! from the enforced account limit, and feeds each change of those holds to
//! the Provider Pack's actor. Nothing here changes a decision or waits.
use super::*;
use policy::quota_hold::{Change, QuotaHolds, Shadow};
use tokio::sync::mpsc;

/// Changes the actor may lag behind. A dropped one is no loss of evidence:
/// each carries the holds it started from.
const PENDING_CHANGES: usize = 256;

/// The shadow's changes in order, once per Controller.
pub fn quota_changes(state: &AppState) -> Option<mpsc::Receiver<Change>> {
    let (sender, receiver) = mpsc::channel(PENDING_CHANGES);
    state.account_controls.quota_changes.set(sender).ok()?;
    Some(receiver)
}

/// Accounts in an account-wide limit whose groups only their actors know.
pub async fn unexplained_quota_limits(state: &Arc<AppState>) -> Vec<String> {
    let Some(controls) = of(state) else {
        return Vec::new();
    };
    if controls.refresh().await.is_err() {
        return Vec::new();
    }
    let shadow = controls.cache.quota_shadow.lock();
    let records = controls.cache.controls.read();
    records
        .values()
        .filter(|control| {
            control.state == AccountState::RateLimited
                && policy::rate_limit_scope(&control.reason).is_none()
                && shadow.holds(&control.account_id).is_none()
        })
        .map(|control| control.account_id.clone())
        .collect()
}

pub fn restore_quota_holds(
    state: &AppState,
    account: &str,
    holds: QuotaHolds,
    revision: i64,
) -> bool {
    let cache = &state.account_controls;
    let mut shadow = cache.quota_shadow.lock();
    cache
        .control(account)
        .is_some_and(|control| shadow.restore(account, &control, holds, revision))
}

impl Controls {
    /// Sent under the shadow's lock, so the actor sees changes in order.
    pub(super) fn change_quota_shadow(&self, change: impl FnOnce(&mut Shadow) -> Option<Change>) {
        let mut shadow = self.cache.quota_shadow.lock();
        if let (Some(change), Some(changes)) = (change(&mut shadow), self.cache.quota_changes.get())
        {
            let _ = changes.try_send(change);
        }
    }

    /// Start observing `account` before a signal changes its control, so the
    /// holds the signal adds to are known.
    pub(super) fn observe_quota_shadow(&self, account: &str) {
        if self.cache.loaded.load(Ordering::Acquire) {
            let control = self.cache.control(account);
            self.cache
                .quota_shadow
                .lock()
                .observe(account, control.as_ref());
        }
    }

    /// Record a committed rate-limit signal as a hold of its own group, with
    /// the end the enforced limit was given.
    pub(super) fn record_quota_shadow(
        &self,
        account: &str,
        transition: &policy::Transition,
        now_ms: i64,
        until_ms: Option<i64>,
    ) {
        if transition.state == AccountState::RateLimited {
            let revision = self.cache.control(account).map_or(0, |c| c.revision);
            let group = policy::rate_limit_scope(&transition.reason);
            self.change_quota_shadow(|shadow| {
                shadow.record(account, group, now_ms, until_ms, revision)
            });
        }
    }

    pub(super) fn compare_quota_shadow(
        &self,
        meta: &SessionMeta,
        input: &GateInput<'_>,
        enforced: &Gate,
    ) {
        // Without the durable records an absent control is not `ok`.
        if !input.admitted || !self.cache.loaded.load(Ordering::Acquire) {
            return;
        }
        let account = meta.provider_account_id.as_str();
        let compared = self.cache.quota_shadow.lock().compare(
            account,
            &meta.id,
            input.control,
            input.quota_group,
            enforced,
            input.now_ms,
        );
        if let Some(compared) = compared {
            tracing::info!(
                account,
                session = %meta.id,
                quota_group = input.quota_group.unwrap_or("unknown"),
                outcome = compared.outcome.as_str(),
                probe_due = compared.probe_due,
                shadow_until_ms = compared.held_until_ms,
                enforced_reason = input.control.map(|control| control.reason.as_str()),
                enforced_until_ms = input.control.and_then(|control| control.until_ms),
                "quota hold shadow compared"
            );
        }
    }
}
