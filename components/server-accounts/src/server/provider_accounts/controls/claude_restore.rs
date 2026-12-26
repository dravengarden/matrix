//! After a restore from a backup every named Claude account starts held: the
//! backup may lack a newer refusal by Anthropic. The hold is an account's
//! ordinary one (`super::claude`) with a reason that only the owner's `clear`
//! ends. No timer, sign-in or successful request does, and nothing is asked.
//!
//! Off by default (`accounts.hold_after_restore`). While it is on, no Claude
//! account accepts anything until this start has looked at both files and stored
//! the holds.
use super::*;
use crate::store::Keep;

/// How far this start is.
#[derive(Default)]
pub(super) struct Restore {
    /// Both database files were looked at, or never will be.
    observed: AtomicBool,
    settled: AtomicBool,
}

impl Restore {
    pub(super) fn home_opened(&self) {
        self.observed.store(true, Ordering::Release);
    }
}

/// The Home is open, or there is none. Before this an unobserved ledger says
/// nothing; after it, it counts as restored if there is a Home.
pub fn files_observed(state: &AppState) {
    state.account_controls.restore.home_opened();
}

/// Whether it is still open if a restore holds the accounts of `provider`.
pub(super) fn usage_open(state: &AppState, provider: &str) -> bool {
    provider == "claude-code"
        && !state
            .account_controls
            .restore
            .settled
            .load(Ordering::Acquire)
        && state
            .service_config
            .get(&crate::config::schema::ACCOUNT_HOLD_AFTER_RESTORE)
}

/// A person says which holds go on, after a restore left nobody certain about them.
/// Every named Claude account is held then. Nothing is asked of the Provider.
///
/// # Errors
/// When nothing is in doubt, or `accept` does not stand for the holds that are there.
/// After any other failure every account stays closed.
pub async fn settle_holds(state: &Arc<AppState>, keep: Keep, accept: &str) -> anyhow::Result<()> {
    let controls =
        of(state).ok_or_else(|| anyhow::anyhow!("account controls need the durable store"))?;
    controls.settle_holds(keep, accept).await
}

impl Controls {
    /// The Claude accounts of the sessions with their owners.
    fn used_accounts(&self) -> Vec<(String, String)> {
        let sessions = self.env.sessions().into_iter().filter(claude::named_claude);
        let account = |meta: SessionMeta| {
            let account = meta.provider_account_id.as_str().to_owned();
            (account, meta.owner_user_id.unwrap_or_default())
        };
        sessions.map(account).collect()
    }

    async fn settle_holds(&self, keep: Keep, accept: &str) -> anyhow::Result<()> {
        let (used, now_ms) = (self.used_accounts(), self.env.now_ms());
        let write = self.cache.writes.lock().await;
        self.store.settle_holds(keep, accept, &used, now_ms).await?;
        self.refresh().await.map_err(anyhow::Error::msg)?;
        drop(write);
        let controls = self.store.account_controls().await?;
        let owners: BTreeSet<_> = controls.iter().map(|one| &one.owner_user_id).collect();
        for owner in owners {
            self.env.account_changed(owner);
        }
        Ok(())
    }

    /// Whether it is still open if a restore holds the Claude account of `meta`.
    pub(super) fn restore_open(&self, meta: &SessionMeta) -> bool {
        claude::named_claude(meta)
            && !self.cache.restore.settled.load(Ordering::Acquire)
            && self.env.hold_after_restore()
    }

    /// Hold the Claude accounts if a file was restored. Until this succeeds
    /// they stay closed, and the next pass tries again.
    pub(super) async fn hold_restored(&self) {
        let restore = &self.cache.restore;
        if restore.settled.load(Ordering::Acquire)
            || !restore.observed.load(Ordering::Acquire)
            || !self.env.hold_after_restore()
        {
            return;
        }
        let used = self.used_accounts();
        let write = self.cache.writes.lock().await;
        if self.put_back(None).await.is_err() {
            return;
        }
        let held = self
            .store
            .hold_claude_after_restore(&used, self.env.now_ms())
            .await;
        let held = match held {
            Ok(held) => held,
            Err(error) => {
                tracing::warn!(error = %format!("{error:#}"), "holding the Claude accounts after a restore failed; they stay closed");
                return;
            }
        };
        // Every gate has to see the holds before the accounts open.
        if self.refresh().await.is_err() {
            return;
        }
        restore.settled.store(true, Ordering::Release);
        drop(write);
        if !held.is_empty() {
            tracing::warn!(
                accounts = held.len(),
                "a database was restored; its Claude accounts are held until the owner releases them"
            );
        }
        for owner in held.iter().collect::<BTreeSet<_>>() {
            self.env.account_changed(owner);
        }
    }
}
