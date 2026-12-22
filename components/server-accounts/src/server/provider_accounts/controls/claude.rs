//! Holding a named Claude account that Anthropic refused
//! (`crate::account_controls::claude_hold` decides what counts).
//!
//! The hold is the account's ordinary control state, so the existing gates
//! keep queued prompts in order and refuse worker launches. Running turns go
//! on. Nothing here asks Anthropic anything: a rejected sign-in is over once
//! the store holds a newer completed one, and every other hold is released by
//! the owner's `clear`.
use super::reconcile::TICK;
use super::*;
use crate::account_controls::claude_hold::{self, ClaudeRefusal};
use crate::remote_runtime::turn_end::TurnEnd;

/// Take over a turn ending of a named Claude account; `true` when it is one.
pub(super) fn observe(state: &Arc<AppState>, meta: &SessionMeta, end: &TurnEnd) -> bool {
    if meta.provider != "claude-code" {
        return false;
    }
    if meta.provider_account_id.is_default() {
        return true;
    }
    if let Some(refusal) = claude_hold::classify(&end.stop_reason)
        && let Some(controls) = of(state)
    {
        let (meta, generation) = (meta.clone(), end.auth_generation);
        // Registered before the ending is acknowledged, so the next queued
        // prompt already waits.
        controls.begin_signal(&meta);
        tokio::spawn(async move { controls.hold_claude(&meta, refusal, generation).await });
    }
    true
}

/// Why the Claude account of `session` accepts no new work now. For the paths
/// that reach a live worker without the launch gate.
pub fn hold_reason(state: &Arc<AppState>, session: &str) -> Option<String> {
    let meta = state.hub.session_info(session)?.meta;
    (meta.provider == "claude-code")
        .then(|| parked_reason(state, &meta))
        .flatten()
}

impl Controls {
    /// Hold the account of `meta`, registered by [`Self::begin_signal`].
    /// Until the store has answered, the account stays parked.
    pub(super) async fn hold_claude(
        &self,
        meta: &SessionMeta,
        refusal: ClaudeRefusal,
        generation: Option<u64>,
    ) {
        while let Err(error) = self.try_hold_claude(meta, refusal, generation).await {
            tracing::warn!(session = %meta.id, error, "holding a refused Claude account failed; retrying");
            tokio::time::sleep(TICK).await;
        }
        self.end_signal(meta.provider_account_id.as_str());
    }

    async fn try_hold_claude(
        &self,
        meta: &SessionMeta,
        refusal: ClaudeRefusal,
        generation: Option<u64>,
    ) -> Result<(), &'static str> {
        let account = &meta.provider_account_id;
        let owner = meta.owner_user_id.as_deref().unwrap_or_default();
        let reason = match refusal {
            ClaudeRefusal::Person(reason) => reason.to_owned(),
            ClaudeRefusal::Login => {
                let current = self.current_login(owner, account, &meta.machine_id).await?;
                // Without a recorded sign-in no new one could end the hold.
                let Some(rejected) = generation.or(current) else {
                    tracing::warn!(
                        account = account.as_str(),
                        "a rejected Claude sign-in has no recorded generation"
                    );
                    return Ok(());
                };
                // A worker of the replaced sign-in may still report late.
                if current.is_some_and(|current| current > rejected) {
                    return Ok(());
                }
                claude_hold::login_reason(&meta.machine_id, rejected)
            }
        };
        let hold = policy::Transition {
            state: AccountState::VerificationRequired,
            reason,
            stop_units: false,
            until_ms: None,
        };
        if self
            .raise(account.as_str(), owner, &meta.provider, &hold)
            .await?
        {
            self.env.account_changed(owner);
        }
        Ok(())
    }

    /// End every rejected-sign-in hold whose Machine completed a newer one.
    pub(super) async fn release_renewed_logins(&self) {
        let held: Vec<Control> = self.cache.controls.read().values().cloned().collect();
        for control in held {
            let Some((machine, rejected)) = claude_hold::rejected_login(&control) else {
                continue;
            };
            let Ok(account) = control.account_id.parse::<ProviderAccountId>() else {
                continue;
            };
            let current = self.current_login(&control.owner_user_id, &account, machine);
            if !matches!(current.await, Ok(Some(current)) if current > rejected) {
                continue;
            }
            // A state written meanwhile wins; the next pass reads it.
            let released = self
                .enter(
                    &control,
                    AccountState::Ok,
                    "signed_in_again",
                    None,
                    Some(control.revision),
                    false,
                )
                .await;
            if released.is_ok() {
                self.env.account_changed(&control.owner_user_id);
            }
        }
    }

    async fn current_login(
        &self,
        owner: &str,
        account: &ProviderAccountId,
        machine: &str,
    ) -> Result<Option<u64>, &'static str> {
        self.store
            .native_login_for_session(owner, account, machine)
            .await
            .map(|login| login.map(|(_, completion)| completion.profile.generation))
            .map_err(|_| "unavailable")
    }
}
