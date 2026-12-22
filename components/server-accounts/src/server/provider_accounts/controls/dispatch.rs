//! The account gate of one dispatch: retired legacy cards, admission,
//! account state and uncertain effects. Sessions of one account run
//! concurrently and nothing is reserved here
//! (`docs/antigravity-real-accounts-design.md`, "Revision 5 simplification"
//! and "Revision 6: concurrent sessions per account").
use super::*;

/// The reason of an `ok` state entered because a rate limit ran out.
pub(super) const RATE_LIMIT_ENDED: &str = "rate_limit_ended";

/// The account gate of every dispatch of `session` (user prompts and
/// supervised follow-ups alike). `Err` is the session's visible wait.
pub async fn before_dispatch(state: &Arc<AppState>, session: &str) -> Result<(), String> {
    // A retired legacy card has no credential left anywhere to resume on.
    if let Some(refusal) = super::super::retirement::session_refusal(state, session) {
        return Err(wait(refusal));
    }
    let info = state.hub.session_info(session);
    let governed = info.is_some_and(|info| governed(&info.meta));
    if !governed {
        return Ok(());
    }
    of(state)
        .ok_or_else(|| wait("account controls need the durable store"))?
        .before_dispatch(session)
        .await
}

/// Hand one prompt of `session` to its runtime through the account gate
/// (supervised follow-ups). `send` runs only after the gate admitted it.
pub async fn handoff<T>(
    state: &Arc<AppState>,
    session: &str,
    send: impl FnOnce() -> Result<T, String>,
) -> Result<T, String> {
    before_dispatch(state, session).await?;
    send()
}

impl Controls {
    /// The account gate of one dispatch, read from the store: admission,
    /// account state (the first dispatch after a rate limit ended resumes
    /// the account) and uncertain effects.
    pub async fn before_dispatch(&self, session: &str) -> Result<(), String> {
        let Some((meta, _)) = self.env.session(session) else {
            return Ok(());
        };
        if !governed(&meta) {
            return Ok(());
        }
        if meta.provider_account_id.is_default() {
            return Err(wait("a named Antigravity account is required"));
        }
        self.refresh().await.map_err(|reason| wait(&reason))?;
        match self.gate(&meta) {
            Gate::Park(reason) => Err(wait(&reason)),
            Gate::Proceed {
                clears_rate_limit: true,
            } => {
                // Only the expired rate limit that admitted this dispatch is
                // cleared: a newer state (a block) read here is refused, and
                // one written after this read fails the revision compare in
                // the store transaction.
                let control = self
                    .cache
                    .control(meta.provider_account_id.as_str())
                    .filter(|control| {
                        control.state == AccountState::RateLimited
                            && control.until_ms.is_some_and(|until| until <= now_ms())
                    })
                    .ok_or_else(|| wait("the account's state changed; send again"))?;
                // A quota group whose usage still shows an exhausted window
                // stays limited until that window resets, instead of
                // spending a dispatch on a certain refusal.
                let owner = meta.owner_user_id.clone().unwrap_or_default();
                let limits = self
                    .env
                    .rate_limits(owner, meta.provider_account_id.clone())
                    .await;
                let hold = policy::hold_after_expiry(
                    policy::rate_limit_scope(&control.reason),
                    limits.as_ref(),
                    now_ms(),
                );
                let (next, reason, until) = match &hold {
                    Some((reason, until)) => {
                        (AccountState::RateLimited, reason.as_str(), Some(*until))
                    }
                    None => (AccountState::Ok, RATE_LIMIT_ENDED, None),
                };
                let written = self
                    .enter(&control, next, reason, until, Some(control.revision), false)
                    .await
                    .map_err(|_| wait("the account's state changed; send again"))?;
                self.change_quota_shadow(|shadow| {
                    shadow.settle(
                        meta.provider_account_id.as_str(),
                        limits.as_ref(),
                        now_ms(),
                        written.revision,
                    )
                });
                // The clear awaited a store write: recheck admission, account
                // state and pending signals before this dispatch proceeds.
                // A hold that ended again meanwhile is reconciled by the
                // next attempt, never sent unchecked.
                match self.gate(&meta) {
                    Gate::Park(reason) => Err(wait(&reason)),
                    Gate::Proceed {
                        clears_rate_limit: true,
                    } => Err(wait("the account's rate limit changed; send again")),
                    Gate::Proceed {
                        clears_rate_limit: false,
                    } => Ok(()),
                }
            }
            Gate::Proceed { .. } => Ok(()),
        }
    }
}
