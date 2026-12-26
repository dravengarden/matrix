//! Holding a named Claude account that Anthropic refused
//! (`crate::account_controls::claude_hold` decides what counts).
//!
//! The hold is the account's ordinary control state, so the existing gates
//! keep queued prompts in order and refuse worker launches; [`send_gate`] asks
//! once more where a command goes to the Machine. Running turns go on. Nothing here
//! asks Anthropic anything: a rejected sign-in is over once the store holds a
//! newer completed one, and every other hold is released by the owner's
//! `clear`. The sessions of a released account start in turn, and so do those of
//! an account whose Controller or Machine was away (`claude_pace`).
use super::claude_pace::{Pace, Runs};
use super::reconcile::TICK;
use super::*;
use crate::account_controls::claude_hold::{self, ClaudeRefusal};
use crate::account_protection::{self, Protection, clock_key, covers};
use crate::remote_runtime::account_gate::{Admission, Gate as SendGate, Recorder};

/// How long the frame that carries a refusal waits to be acknowledged for the
/// hold to be stored. After that the connection starts over and repeats it.
const STORED_WITHIN: std::time::Duration = std::time::Duration::from_secs(5);

const NEXT_START: &str = wait_reason::START_TURN;

/// Where one start may be taken: when the queue is dispatched, and when the
/// command goes to the Machine. Work can stay between the two for long.
#[derive(Default)]
pub(super) struct Paces {
    dispatch: Pace,
    transport: Pace,
    runs: Runs,
}

impl Paces {
    pub(super) fn both(&self) -> [&Pace; 2] {
        [&self.dispatch, &self.transport]
    }
}

/// Stores the hold of a refused account. The account is parked as soon as the
/// refusal is seen, also while the store cannot be written.
pub fn refusal_recorder(state: &Arc<AppState>) -> Recorder {
    let weak = Arc::downgrade(state);
    Arc::new(move |failure| {
        let refusal = claude_hold::classify(&failure.ending)?;
        let state = weak.upgrade()?;
        let meta = state.hub.session_info(&failure.session_id)?.meta;
        let stored = hold_now(&state, &meta, refusal, failure.auth_generation)?;
        Some(Box::pin(async move {
            tokio::time::timeout(STORED_WITHIN, stored)
                .await
                .map_err(|error| format!("the store did not answer: {error}"))?
                .map_err(|error| error.to_string())
        }))
    })
}

/// Parks the account of `meta` at once and stores its hold. `None`: it has none. That of
/// a Provider which only the table names gets none yet (see [`super::keeps_holds`]).
pub(super) fn hold_now(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    refusal: ClaudeRefusal,
    generation: Option<u64>,
) -> Option<tokio::task::JoinHandle<()>> {
    if !named_claude(meta) {
        return None;
    }
    let (controls, meta) = (of(state)?, meta.clone());
    controls.begin_signal(&meta);
    Some(tokio::spawn(async move {
        controls.hold_claude(&meta, refusal, generation).await;
    }))
}

/// The last look at the account before a command goes to the Machine.
pub fn send_gate(state: &Arc<AppState>) -> SendGate {
    let weak = Arc::downgrade(state);
    Arc::new(move |meta, take| {
        let Some(controls) = weak.upgrade().as_ref().and_then(of) else {
            return Admission::Held;
        };
        if holds(meta) && controls.refusal(meta).is_some() {
            return Admission::Held;
        }
        if !in_turn(meta) {
            return Admission::Open;
        }
        let pace = &controls.cache.claude_paces.transport;
        controls
            .next_start(pace, meta, take)
            .map_or(Admission::Open, Admission::After)
    })
}

/// Whether the turn that runs in a session may still be told to finish. No
/// account with controls is told while it is held.
pub fn hint_gate(state: &Arc<AppState>) -> crate::remote_runtime::account_gate::Hint {
    let weak = Arc::downgrade(state);
    Arc::new(move |meta| {
        let state = weak.upgrade();
        let controls = state.as_ref().and_then(of);
        controls.is_some_and(|controls| !governed(meta) || controls.refusal(meta).is_none())
    })
}

/// Why the refused Claude account of `session` accepts nothing now, for the
/// paths that reach a live worker without the launch gate.
pub fn hold_reason(state: &Arc<AppState>, session: &str) -> Option<String> {
    let meta = state.hub.session_info(session)?.meta;
    if !holds(&meta) {
        return None;
    }
    of(state)?.refusal(&meta)
}

/// Why the session's queue waits although its account is open: another one
/// started just now. `take` starts it. The Machine write asks its own pace
/// again; what that would refuse stays in the queue, where a restart finds it.
///
/// In a crash loop only a person starts a worker, in a session made by hand
/// (`crash_brake`).
pub fn start_wait(
    state: &Arc<AppState>,
    meta: &SessionMeta,
    take: bool,
    asked: &crate::core::Asked,
) -> Option<&'static str> {
    if crash_brake::holds_back(state, meta, take, asked) {
        return Some(wait_reason::CRASH_LOOP);
    }
    if !in_turn(meta) {
        return None;
    }
    let controls = of(state)?;
    let paces = &controls.cache.claude_paces;
    if !take {
        paces.dispatch.wanted(meta);
    }
    controls
        .next_start(&paces.transport, meta, false)
        .or_else(|| controls.next_start(&paces.dispatch, meta, take))
        .map(|_| NEXT_START)
}

/// The turn of an automation's run to send its first prompt. The next run of
/// the account waits until it is dropped, and a gap from then on.
pub struct RunTurn {
    cache: Arc<Cache>,
    account: String,
}

impl Drop for RunTurn {
    fn drop(&mut self) {
        self.cache.claude_paces.runs.end(&self.account);
    }
}

/// Take the turn of a run for `account`, or say when to ask again. Unlike the
/// starts of sessions, runs are always spaced, and they wait for sessions that
/// wait themselves. `None`: runs of this Provider need no turn.
pub fn run_turn(
    state: &AppState,
    provider: &str,
    account: &ProviderAccountId,
) -> Result<Option<RunTurn>, std::time::Duration> {
    let table = account_protection::of(provider, account.is_default()).spaces_runs();
    if !covers("runs", provider, provider == "claude-code", table) {
        return Ok(None);
    }
    let cache = &state.account_controls;
    if let Some(rest) = cache.brake_rest() {
        return Err(rest);
    }
    let paces = &cache.claude_paces;
    let account = clock_key(provider, account);
    let sessions = paces.both().map(|pace| pace.before_run(&account));
    let sessions = sessions.into_iter().max().flatten();
    match paces.runs.take(&account, paces.transport.gap(), sessions) {
        Some(wait) => Err(wait),
        None => Ok(Some(RunTurn {
            cache: Arc::clone(cache),
            account,
        })),
    }
}

/// The queue of `meta` waits because its Machine cannot be reached.
pub fn cut_off(state: &Arc<AppState>, meta: &SessionMeta) {
    if in_turn(meta)
        && let Some(controls) = of(state)
    {
        let now = controls.env.now_ms();
        for pace in controls.cache.claude_paces.both() {
            pace.cut_off(meta, now);
        }
    }
}

/// `machine` connects. Everything that waited for it may want to start now,
/// so call this before the connection carries anything.
pub fn machine_connects(state: &Arc<AppState>, machine: &str) {
    let Some(controls) = of(state) else { return };
    let accounts: HashSet<_> = controls
        .env
        .sessions()
        .into_iter()
        .filter(|meta| in_turn(meta) && meta.machine_id == machine)
        .map(|meta| clock_key(&meta.provider, &meta.provider_account_id))
        .collect();
    let now = controls.env.now_ms();
    for pace in controls.cache.claude_paces.both() {
        for account in &accounts {
            pace.recover(account, now);
        }
    }
}

/// Space the starts of every Claude account by `gap` instead.
#[cfg(any(test, feature = "test-support"))]
pub fn set_start_gap(state: &AppState, gap: std::time::Duration) {
    for pace in state.account_controls.claude_paces.both() {
        pace.set_gap(gap);
    }
}

pub(super) fn named_claude(meta: &SessionMeta) -> bool {
    meta.provider == "claude-code" && !meta.provider_account_id.is_default()
}

pub(super) fn protection(meta: &SessionMeta) -> Protection {
    account_protection::of(&meta.provider, meta.provider_account_id.is_default())
}

/// Whether a refusal holds the account of `meta`.
pub(super) fn holds(meta: &SessionMeta) -> bool {
    let table = protection(meta).held_by_refusals();
    covers("refusals", &meta.provider, named_claude(meta), table)
}

/// Whether the sessions of its account start in turn.
fn in_turn(meta: &SessionMeta) -> bool {
    let table = protection(meta).spaces_sessions();
    covers("session_starts", &meta.provider, named_claude(meta), table)
}

/// Whether they wait for a person in a crash loop.
pub(super) fn waits_in_crash_loop(meta: &SessionMeta) -> bool {
    let table = protection(meta).waits_in_crash_loop();
    covers("crash_loop", &meta.provider, named_claude(meta), table)
}

impl Controls {
    /// Reads the cache alone, never the Hub or a runtime: the transport asks
    /// while it holds its own locks. A used-up quota is not a refusal; the
    /// gates before this one own it.
    pub(super) fn refusal(&self, meta: &SessionMeta) -> Option<String> {
        if !self.cache.loaded.load(Ordering::Acquire) {
            return Some(wait_reason::CONTROLS_LOADING.into());
        }
        if let Some(reason) = self.unsettled(meta) {
            return Some(reason.into());
        }
        let control = self.cache.control(meta.provider_account_id.as_str())?;
        match control.state {
            AccountState::Ok | AccountState::RateLimited => None,
            state => Some(
                claude_hold::describe(&control.reason)
                    .unwrap_or_else(|| state.describe_for(&control.provider_id))
                    .to_owned(),
            ),
        }
    }

    fn next_start(
        &self,
        pace: &Pace,
        meta: &SessionMeta,
        take: bool,
    ) -> Option<std::time::Duration> {
        let control = self.cache.control(meta.provider_account_id.as_str());
        let release = control.as_ref().and_then(claude_hold::release);
        pace.wait(meta, release, self.env.now_ms(), take)
    }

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
                match generation.or(current) {
                    // A worker of the replaced sign-in may still report late.
                    Some(rejected) if current.is_some_and(|current| current > rejected) => {
                        return Ok(());
                    }
                    Some(rejected) => claude_hold::login_reason(&meta.machine_id, rejected),
                    // No later sign-in could be told from the rejected one.
                    None => claude_hold::UNKNOWN_LOGIN.to_owned(),
                }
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
                    claude_hold::SIGNED_IN_AGAIN,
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
            .map_err(|error| {
                tracing::warn!(account = account.as_str(), %error, "reading the current Claude sign-in failed");
                "unavailable"
            })
    }
}
