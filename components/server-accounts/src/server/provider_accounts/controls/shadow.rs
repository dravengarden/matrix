//! Reports where independent quota holds would decide a dispatch differently
//! from the enforced account limit. Nothing here changes a decision, waits,
//! or writes; the holds are lost on restart.
use super::*;

impl Controls {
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

    /// Record a committed rate-limit signal as a hold of its own group.
    pub(super) fn record_quota_shadow(&self, account: &str, transition: &policy::Transition) {
        if transition.state == AccountState::RateLimited {
            self.cache.quota_shadow.lock().record(
                account,
                policy::rate_limit_scope(&transition.reason),
                now_ms(),
                transition.until_ms,
            );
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
