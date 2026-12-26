//! Account controls of named-only Providers (Antigravity) on the Controller
//! (`docs/antigravity-real-accounts-design.md`, "Account controls", "Kill
//! switch and logout" and "Revision 5 simplification"). The policy lives in
//! `crate::account_controls`; the durable records in
//! `crate::store::account_controls`. This module applies them at every
//! boundary:
//!
//! - admission (`accounts.antigravity_admitted`) and the kill switch at
//!   login start and completion, session creation ([`super::named_only_admitted`]),
//!   every prompt dispatch ([`Controls::before_dispatch`]) and every worker
//!   launch or revival ([`revival_gate`]);
//! - concurrent sessions per account ("Revision 6"): every session runs its
//!   own daemon unit over the shared account home, so nothing here gates a
//!   session on another session of the same account;
//! - backend signals: a governed session's turn ending moves its account to
//!   the state the proxy's structured result names; nothing waits for or is
//!   settled by a turn ending;
//! - Machine fences that stop or admit the account's units.
//!
//! Prompts never leave the durable queue while parked: a refused dispatch
//! requeues its prompt with the reason as the session's visible wait.
use super::*;
use crate::account_controls::{
    self as policy, AccountState, Control, Fence, FenceState, Gate, GateInput,
};
use crate::account_protection::{self, covers};
use crate::core::{SessionMeta, wait_reason};
use crate::provider_account::{
    AccountFenceAction, AccountFenceObservation, AccountFenceRequest, ProviderAccountId,
};
use crate::store::account_controls::StateChange;
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};

mod claude;
mod claude_pace;
mod claude_restore;
mod crash_brake;
mod dispatch;
pub mod http;
mod logout;
mod plan;
mod quota;
mod reconcile;
pub mod side_question;
#[cfg(any(test, feature = "test-support"))]
pub use claude::set_start_gap;
pub use claude::{
    RunTurn, cut_off, hint_gate, hold_reason as claude_hold, machine_connects, refusal_recorder,
    run_turn, send_gate, start_wait,
};
pub use claude_restore::{files_observed, settle_holds};
pub use crash_brake::{
    Starts, Uptime, braked, opened_by_hand, start_brake, start_held, waited_until_ms,
};
pub use dispatch::{before_dispatch, handoff};
pub use quota::{
    ConfirmedQuotaHold, QuotaHoldCheck, account_has_active_issue, account_is_stopped,
    inspect_quota_hold, quota_accounts, quota_changes, restore_quota_holds,
};
pub use reconcile::{start, turn_end_listener};

/// The current value of the `model` option in an ACP options list.
fn model_option(options: &Value) -> Option<Value> {
    options
        .as_array()?
        .iter()
        .find(|option| option.get("id").and_then(Value::as_str) == Some("model"))?
        .get("currentValue")
        .cloned()
}

/// What the controls observe of the rest of the Controller. [`AppEnv`] is
/// the production binding; tests substitute their own.
pub trait Env: Send + Sync + 'static {
    /// A session's metadata and whether a prompt of it is in flight.
    fn session(&self, id: &str) -> Option<(SessionMeta, bool)>;
    fn sessions(&self) -> Vec<SessionMeta>;
    /// Tell `owner`'s clients to read their accounts again.
    fn account_changed(&self, _owner: &str) {}
    fn worker(&self, session: &str) -> Option<crate::runtime_wire::WorkerSnapshot>;
    fn machine_connected(&self, machine: &str) -> bool;
    /// Connection incarnation token for `machine` (`None` when offline), used
    /// to replay confirmed active `Stop` fences once per Machine reconnect.
    fn machine_connection_epoch(&self, machine: &str) -> Option<u64> {
        self.machine_connected(machine).then_some(1)
    }
    fn admitted(&self, account: &ProviderAccountId) -> bool;
    /// Whether known quota holds decide dispatches (`accounts.quota_holds`).
    /// Off, the durable limit alone does.
    fn quota_holds_enforced(&self) -> bool {
        true
    }
    /// Whether a restored database holds the Claude accounts
    /// (`accounts.hold_after_restore`).
    fn hold_after_restore(&self) -> bool {
        false
    }
    fn now_ms(&self) -> i64 {
        now_ms()
    }
    /// Machines with acknowledged portable Antigravity replicas, including
    /// ones that have never launched a session on this account.
    fn portable_machines(&self, _account: &str) -> Result<Vec<String>, &'static str> {
        Ok(Vec::new())
    }
    /// Every model value the Controller holds for a session: its durable
    /// selection and the agent's last advertised value.
    fn models(&self, session: &str) -> Vec<String>;
    /// The `rate_limits` of the account's last usage observation, if any.
    fn rate_limits(
        &self,
        owner: String,
        account: ProviderAccountId,
    ) -> futures::future::BoxFuture<'static, Option<Value>>;
    fn setting(&self, key: &str) -> Option<Value>;
    /// Publish a setting the caller already wrote durably (in memory only:
    /// every writer persists first, under the controls' writer lock).
    fn set_setting(&self, key: String, value: Value);
    fn fence(
        &self,
        machine: String,
        request: AccountFenceRequest,
    ) -> futures::future::BoxFuture<'static, Result<AccountFenceObservation, String>>;
    /// Run one native logout on `machine` (the Machine's existing native
    /// logout command; sandboxed accounts use the daemon's logout unit), only
    /// while the Machine's enrollment is the one that holds the credential
    /// (`recipient_fingerprint`), so a re-enrolled Machine never certifies it.
    fn native_logout(
        &self,
        machine: String,
        recipient_fingerprint: String,
        expected_conn_epoch: u64,
        request: crate::provider_account::NativeLogoutRequest,
    ) -> futures::future::BoxFuture<
        'static,
        Result<crate::provider_account::NativeLogoutObservation, String>,
    >;

    /// Stop every active/unconfirmed Target Machine background command for an
    /// account whose control state stops units (`Suspended | Blocked | NeedsAttention`).
    fn stop_account_background_commands(
        &self,
        _account_id: String,
        _reason: String,
    ) -> futures::future::BoxFuture<'static, bool> {
        Box::pin(async { true })
    }

    /// Stop every active/unconfirmed Stage 4 Target-hosted workflow and child
    /// agent for an account whose control state stops units.
    fn stop_account_workflows(
        &self,
        _account_id: String,
        _reason: String,
    ) -> futures::future::BoxFuture<'static, bool> {
        Box::pin(async { true })
    }

    /// Whether `(meta.provider_account_id, pinned agy_build)` has an explicit
    /// acceptance grant for M2 Antigravity Orchestrator models
    /// (`docs/antigravity-d3-background-commands.md` §7.4). Fails closed (`false`).
    fn orchestrator_accepted(&self, _meta: &SessionMeta) -> bool {
        false
    }

    /// Catalog generations (`"<provider_version>@<artifact_digest>"`) of
    /// Antigravity where `account` holds a matching M2 Orchestrator grant.
    fn orchestrator_accepted_generations(&self, _account: &ProviderAccountId) -> Vec<String> {
        Vec::new()
    }
}

/// The production [`Env`].
pub struct AppEnv(Arc<AppState>);

impl Env for AppEnv {
    fn session(&self, id: &str) -> Option<(SessionMeta, bool)> {
        let info = self.0.hub.session_info(id)?;
        Some((info.meta, self.0.hub.session_has_in_flight_prompt(id)))
    }

    fn sessions(&self) -> Vec<SessionMeta> {
        self.0.hub.session_list()
    }

    fn worker(&self, session: &str) -> Option<crate::runtime_wire::WorkerSnapshot> {
        let machine = self.0.hub.session_info(session)?.meta.machine_id;
        self.0
            .runtime_router
            .runtime(&machine)?
            .worker_snapshot(session)
    }

    fn machine_connected(&self, machine: &str) -> bool {
        self.0.machine_control.operation_connection(machine).is_ok()
    }

    fn machine_connection_epoch(&self, machine: &str) -> Option<u64> {
        self.0
            .machine_control
            .operation_connection(machine)
            .ok()
            .map(|token| token.conn_epoch())
    }

    fn admitted(&self, account: &ProviderAccountId) -> bool {
        admitted(&self.0, account)
    }

    fn quota_holds_enforced(&self) -> bool {
        self.0
            .service_config
            .get(&crate::config::schema::ACCOUNT_QUOTA_HOLDS)
    }

    fn hold_after_restore(&self) -> bool {
        self.0
            .service_config
            .get(&crate::config::schema::ACCOUNT_HOLD_AFTER_RESTORE)
    }

    fn portable_machines(&self, account: &str) -> Result<Vec<String>, &'static str> {
        let id =
            ProviderAccountId::try_from(account.to_owned()).map_err(|_| "account_unavailable")?;
        self.0
            .provider_auth
            .existing_account(&id)
            .map_or(Ok(Vec::new()), |vault| {
                vault
                    .delivery_machines("antigravity")
                    .map_err(|_| "unavailable")
            })
    }

    fn models(&self, session: &str) -> Vec<String> {
        let selected = self
            .0
            .hub
            .config_preferences(session)
            .and_then(|preferences| preferences.get("model").cloned());
        let advertised = self
            .0
            .hub
            .persisted_config_options(session)
            .and_then(|options| model_option(&options));
        [selected, advertised]
            .into_iter()
            .flatten()
            .filter_map(|value| value.as_str().map(str::to_owned))
            .collect()
    }

    fn rate_limits(
        &self,
        owner: String,
        account: ProviderAccountId,
    ) -> futures::future::BoxFuture<'static, Option<Value>> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            let value = super::usage::read_one(&state, &owner, &account)
                .await
                .ok()?;
            Some(value["usage"]["rate_limits"].clone()).filter(Value::is_object)
        })
    }

    fn setting(&self, key: &str) -> Option<Value> {
        self.0.hub.setting(key)
    }

    fn account_changed(&self, owner: &str) {
        self.0.hub.broadcast_account_usage_changed(owner);
    }

    fn set_setting(&self, key: String, value: Value) {
        self.0.hub.load_settings(vec![(key, value)]);
    }

    fn fence(
        &self,
        machine: String,
        request: AccountFenceRequest,
    ) -> futures::future::BoxFuture<'static, Result<AccountFenceObservation, String>> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            state
                .machine_control
                .account_sandbox_fence(&machine, &request)
                .await
        })
    }

    fn native_logout(
        &self,
        machine: String,
        recipient_fingerprint: String,
        expected_conn_epoch: u64,
        request: crate::provider_account::NativeLogoutRequest,
    ) -> futures::future::BoxFuture<
        'static,
        Result<crate::provider_account::NativeLogoutObservation, String>,
    > {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            // Every refusal before the command is enqueued says so
            // (`logout::UNSENT`): an unblock may still cancel the target.
            let unsent = |detail: &str| format!("{}{detail}", logout::UNSENT);
            state
                .machine_control
                .check_account_admission(&machine, &request.provider_id, &request.account_id)
                .map_err(unsent)?;
            let store = state.store.as_ref().ok_or_else(|| unsent("unavailable"))?;
            // The connection is captured before the enrollment is checked: a
            // re-enrollment after this point replaces the captured
            // connection (refused below), and one before it changes the key.
            let (connection, _) = state
                .machine_control
                .connection_protocol(&machine)
                .ok_or_else(|| unsent("machine_offline"))?;
            if connection.conn_epoch() != expected_conn_epoch {
                return Err(unsent("machine_stop_not_confirmed_on_connection"));
            }
            let key = store
                .machine_encryption_public_key(&machine)
                .await
                .map_err(|_| unsent("unavailable"))?
                .ok_or_else(|| unsent("machine_unavailable"))?;
            if crate::admin::hex_sha256(key.as_bytes()) != recipient_fingerprint
                || !state.machine_control.is_current(&connection)
            {
                return Err(unsent("machine_enrollment_changed"));
            }
            let pending = state
                .machine_control
                .begin_native_logout(&connection, &machine, &request)
                .map_err(|detail| unsent(&detail))?;
            let observation = pending.await?;
            // Evidence from a connection replaced meanwhile (a re-enrolled
            // Machine) is never recorded.
            if !state.machine_control.is_current(&connection) {
                return Err("machine_connection_replaced".to_owned());
            }
            Ok(observation)
        })
    }

    fn stop_account_background_commands(
        &self,
        account_id: String,
        reason: String,
    ) -> futures::future::BoxFuture<'static, bool> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            let Some(store) = state.store.as_ref() else {
                return true;
            };
            crate::machine_control::background_command::stop_account_background_commands(
                store,
                &state.machine_control,
                &account_id,
                &reason,
            )
            .await
        })
    }

    fn stop_account_workflows(
        &self,
        account_id: String,
        reason: String,
    ) -> futures::future::BoxFuture<'static, bool> {
        let state = Arc::clone(&self.0);
        Box::pin(async move {
            super::revocation::stop_account_workflows_confirmed(&state, &account_id, &reason).await
        })
    }

    fn orchestrator_accepted(&self, meta: &SessionMeta) -> bool {
        if meta.provider != "antigravity"
            || meta.provider_account_id.is_default()
            || !policy::release_supports_m2_orchestrator(&meta.provider_version)
        {
            return false;
        }
        let Some(agy_build) = self
            .0
            .provider_catalog
            .antigravity_agy_build(&meta.provider_version, &meta.provider_generation_digest)
        else {
            return false;
        };
        let grants = self
            .0
            .service_config
            .get(&crate::config::schema::ACCOUNT_ANTIGRAVITY_ORCHESTRATOR_GRANTS);
        policy::orchestrator_grant_matches(&grants, meta.provider_account_id.as_str(), &agy_build)
    }

    fn orchestrator_accepted_generations(&self, account: &ProviderAccountId) -> Vec<String> {
        if account.is_default() {
            return Vec::new();
        }
        let grants = self
            .0
            .service_config
            .get(&crate::config::schema::ACCOUNT_ANTIGRAVITY_ORCHESTRATOR_GRANTS);
        if grants.is_empty() {
            return Vec::new();
        }
        let mut accepted = Vec::new();
        for entry in self.0.provider_catalog.entries() {
            if entry.provider_id != "antigravity"
                || !policy::release_supports_m2_orchestrator(&entry.provider_version)
            {
                continue;
            }
            let digest = entry.artifact_digest.as_deref().unwrap_or("");
            if let Some(agy_build) = self
                .0
                .provider_catalog
                .antigravity_agy_build(&entry.provider_version, digest)
                && policy::orchestrator_grant_matches(&grants, account.as_str(), &agy_build)
            {
                accepted.push(format!("{}@{digest}", entry.provider_version));
            }
        }
        accepted.sort();
        accepted.dedup();
        accepted
    }
}

/// The Controller's view of the durable records, refreshed after every write
/// and by the reconciler. Synchronous gates read it; dispatch reloads it.
#[derive(Default)]
pub struct Cache {
    controls: parking_lot::RwLock<HashMap<String, Control>>,
    fences: parking_lot::RwLock<Vec<Fence>>,
    /// Fence operations with a Machine command in flight.
    fencing: parking_lot::Mutex<HashSet<String>>,
    /// Confirmed `Stop` fences already replayed on a Machine's current
    /// connection epoch `(machine_id, conn_epoch, operation_id)`.
    replayed_stop_fences: parking_lot::Mutex<HashSet<(String, u64, String)>>,
    /// Backend signals of each account observed but not yet committed: the
    /// account's dispatches and revivals wait for them (fail closed).
    pending_signals: parking_lot::Mutex<HashMap<String, usize>>,
    claude_paces: claude::Paces,
    /// Set when this process is one of a crash loop.
    crash_brake: std::sync::OnceLock<crash_brake::Brake>,
    side_questions: side_question::SideQuestions,
    restore: claude_restore::Restore,
    /// Serializes this process's control writers (state, admission, logout)
    /// with every dispatch's eligibility check and handoff.
    writes: Arc<tokio::sync::Mutex<()>>,
    /// The quota holds of each account that has them known. They decide its
    /// dispatches while `accounts.quota_holds` is on (`policy::quota_hold`).
    quota_holds: parking_lot::Mutex<policy::quota_hold::KnownHolds>,
    /// Where their changes go to be repeated by the Provider Pack.
    quota_changes: std::sync::OnceLock<tokio::sync::mpsc::Sender<policy::quota_hold::Change>>,
    /// Refresh ordering: a load applies only when no load that started
    /// later already applied, so an older snapshot never replaces a newer
    /// one (a block is never reopened by a slow concurrent refresh).
    loads_started: AtomicU64,
    load_applied: parking_lot::Mutex<u64>,
    loaded: AtomicBool,
    /// The last load had no row for an account that had one.
    rows_lost: AtomicBool,
}

impl Cache {
    fn control(&self, account: &str) -> Option<Control> {
        self.controls.read().get(account).cloned()
    }

    async fn blocked(&self, store: &Store, account: &str) -> Result<bool, &'static str> {
        let stored = store.account_control(account).await;
        Ok(stored
            .map_err(|_| "unavailable")?
            .or_else(|| self.control(account))
            .is_some_and(|control| control.state == AccountState::Blocked))
    }

    /// A refusal of `account` is still being recorded.
    fn signal_pending(&self, account: &str) -> bool {
        let pending = self.pending_signals.lock();
        pending.get(account).is_some_and(|pending| *pending > 0)
    }

    fn account_fences(&self, account: &str) -> Vec<Fence> {
        self.fences
            .read()
            .iter()
            .filter(|fence| fence.account_id == account)
            .cloned()
            .collect()
    }
}

const SIGNAL_PENDING: &str = wait_reason::SIGNAL_PENDING;

fn wait(reason: &str) -> String {
    format!("{}{reason}", crate::server::WAIT_PREFIX)
}

/// Whether the Service admits `account` (`accounts.antigravity_admitted`).
pub fn admitted(state: &AppState, account: &ProviderAccountId) -> bool {
    !account.is_default()
        && state
            .service_config
            .get(&crate::config::schema::ACCOUNT_ANTIGRAVITY_ADMITTED)
            .iter()
            .any(|id| id == account.as_str())
}

/// Serialize the last portable observation admission with control writers.
pub(super) async fn observation_guard<'a>(
    state: &'a AppState,
    provider: &str,
) -> Option<tokio::sync::MutexGuard<'a, ()>> {
    if has_controls(provider) {
        Some(state.account_controls.writes.lock().await)
    } else {
        None
    }
}

/// Hold back every write of an account's controls while the result lives.
#[cfg(any(test, feature = "test-support"))]
pub async fn stall_writes(state: &AppState) -> tokio::sync::OwnedMutexGuard<()> {
    Arc::clone(&state.account_controls.writes)
        .lock_owned()
        .await
}

/// The kill switch, checked wherever admission is (login, session creation),
/// read from the store: an unloaded or stale cache is never permission.
///
/// A record that is gone was lost, so the last one known still counts.
pub async fn blocked(state: &AppState, account: &ProviderAccountId) -> Result<bool, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    state
        .account_controls
        .blocked(store, account.as_str())
        .await
}

/// What is known about an account that has controls.
enum Standing {
    /// A refusal is being stored, or a restore is not dealt with yet.
    Unsettled,
    Is(AccountState),
}

impl Standing {
    /// Not knowing counts as a hold.
    fn is_held(&self, stops: fn(AccountState) -> bool) -> bool {
        match self {
            Self::Unsettled => true,
            Self::Is(state) => stops(*state),
        }
    }
}

/// Read from the store; a record that is gone was lost, so the last one known
/// still counts.
async fn standing(
    state: &AppState,
    provider: &str,
    account: &ProviderAccountId,
) -> Result<Standing, &'static str> {
    if account.is_default() || !has_controls(provider) {
        return Ok(Standing::Is(AccountState::Ok));
    }
    let cache = &state.account_controls;
    if cache.signal_pending(account.as_str()) || claude_restore::usage_open(state, provider) {
        return Ok(Standing::Unsettled);
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    let stored = store.account_control(account.as_str()).await;
    Ok(stored
        .map_err(|error| {
            tracing::warn!(%error, account = account.as_str(), "cannot read whether the account is on hold");
            "unavailable"
        })?
        .or_else(|| cache.control(account.as_str()))
        .map_or(Standing::Is(AccountState::Ok), |control| {
            Standing::Is(control.state)
        }))
}

/// The same from memory, for the moment a request is handed to a Machine: a
/// refusal that arrived since [`standing`] is known here at once.
fn standing_now(state: &AppState, account: &ProviderAccountId) -> Standing {
    let cache = &state.account_controls;
    if cache.signal_pending(account.as_str()) {
        return Standing::Unsettled;
    }
    let known = cache.control(account.as_str());
    Standing::Is(known.map_or(AccountState::Ok, |control| control.state))
}

/// Whether usage readings of `account` stop: it is on hold for a verification or a
/// suspension, or that is not known yet.
pub async fn usage_held(
    state: &AppState,
    provider: &str,
    account: &ProviderAccountId,
) -> Result<bool, &'static str> {
    let standing = standing(state, provider, account).await?;
    Ok(standing.is_held(AccountState::stops_usage))
}

/// [`usage_held`] from memory.
pub fn usage_held_now(state: &AppState, account: &ProviderAccountId) -> bool {
    standing_now(state, account).is_held(AccountState::stops_usage)
}

/// Whether a due automatic reset of `account` waits, for the owner in one sentence.
pub async fn scheduled_reset_waits(
    state: &AppState,
    provider: &str,
    account: &ProviderAccountId,
) -> Result<Option<&'static str>, &'static str> {
    let standing = standing(state, provider, account).await?;
    if !standing.is_held(AccountState::stops_scheduled_resets) {
        return Ok(None);
    }
    Ok(Some(match standing {
        Standing::Is(AccountState::VerificationRequired) => {
            "The scheduled reset waits: the account has to be verified."
        }
        Standing::Is(AccountState::LocationUnsupported) => {
            "The scheduled reset waits: the account was refused from the Machine's location."
        }
        Standing::Is(AccountState::Suspended) => {
            "The scheduled reset waits: the account is suspended."
        }
        Standing::Is(AccountState::Blocked) => "The scheduled reset waits: the account is blocked.",
        Standing::Is(AccountState::UnknownRefusal) => {
            "The scheduled reset waits: the account was refused for a reason Matrix does not know."
        }
        Standing::Is(AccountState::NeedsAttention) => {
            "The scheduled reset waits: the account needs your attention."
        }
        Standing::Unsettled | Standing::Is(AccountState::Ok | AccountState::RateLimited) => {
            "The scheduled reset waits: the state of the account is being checked."
        }
    }))
}

/// [`scheduled_reset_waits`] from memory.
pub fn scheduled_reset_waits_now(state: &AppState, account: &ProviderAccountId) -> bool {
    standing_now(state, account).is_held(AccountState::stops_scheduled_resets)
}

fn governed(meta: &SessionMeta) -> bool {
    let default = meta.provider_account_id.is_default();
    let older = crate::provider_account::named_only(&meta.provider)
        || (!default && crate::provider_account::supports_account_controls(&meta.provider));
    let table = claude::protection(meta).has_controls();
    covers("controls", &meta.provider, older, table)
}

/// Whether named accounts of `provider` can be blocked and cleared.
pub(super) fn has_controls(provider: &str) -> bool {
    let older = crate::provider_account::supports_account_controls(provider);
    let table = account_protection::of(provider, false).has_controls();
    covers("named_controls", provider, older, table)
}

/// Whether holds of its named accounts are stored. Those that only the table names are
/// read and enforced, but none is made: the release before this one would not see it,
/// and it must stay possible to go back there.
fn keeps_holds(provider: &str) -> bool {
    crate::provider_account::supports_account_controls(provider)
}

pub fn uncertain_key(session: &str) -> String {
    format!(
        "{}{session}",
        crate::core::settings_keys::SESSION_UNCERTAIN_EFFECT_ACK_PREFIX
    )
}

/// The account controls bound to one Controller.
#[derive(Clone)]
pub struct Controls {
    env: Arc<dyn Env>,
    store: Store,
    cache: Arc<Cache>,
}

/// The controls of `state`; `None` without a durable store.
pub fn of(state: &Arc<AppState>) -> Option<Controls> {
    Some(Controls {
        env: Arc::new(AppEnv(Arc::clone(state))),
        store: state.store.clone()?,
        cache: Arc::clone(&state.account_controls),
    })
}

/// The quota group the dispatch gate uses for `meta` (`None` when unknown or on
/// legacy Antigravity releases).
pub fn session_dispatch_group(state: &Arc<AppState>, meta: &SessionMeta) -> Option<&'static str> {
    of(state).and_then(|controls| controls.dispatch_group(meta))
}

/// Why a governed session's queue stays parked now (cached view).
pub fn parked_reason(state: &Arc<AppState>, meta: &SessionMeta) -> Option<String> {
    if super::retirement::session_retired(state, meta) {
        return Some(wait(super::retirement::SESSION_RETIRED));
    }
    if !governed(meta) {
        return None;
    }
    match of(state) {
        Some(controls) => controls.parked_reason(meta),
        None => Some("account controls need the durable store".into()),
    }
}

/// The final, synchronous recheck of a governed session's dispatch at the
/// prompt handoff (after any asynchronous recovery since
/// [`before_dispatch`]): the session's visible wait when it must park now.
/// `cmid` names the prompt.
pub fn handoff_refusal(state: &Arc<AppState>, session: &str, cmid: Option<&str>) -> Option<String> {
    let meta = state.hub.session_info(session)?.meta;
    let reason = parked_reason(state, &meta)
        .or_else(|| {
            governed(&meta)
                .then(|| of(state))
                .flatten()
                .and_then(|controls| controls.handoff_reason(&meta))
        })
        .or_else(|| {
            let asked = state.hub.asked_dispatch(session, cmid);
            start_wait(state, &meta, true, &asked).map(str::to_owned)
        });
    reason.map(|reason| wait(&reason))
}

/// Every worker revival of a governed session: admitted and `ok` (a rate
/// limit after its end counts as resumable).
pub fn revival_gate(state: &Arc<AppState>, meta: &SessionMeta) -> Result<(), String> {
    if super::retirement::session_retired(state, meta) {
        return Err(wait(super::retirement::SESSION_RETIRED));
    }
    if !governed(meta) {
        return Ok(());
    }
    of(state)
        .ok_or_else(|| wait("account controls need the durable store"))?
        .revival_gate(meta)
}

impl Controls {
    #[cfg(test)]
    pub fn new(env: Arc<dyn Env>, store: Store, cache: Arc<Cache>) -> Self {
        Self { env, store, cache }
    }

    /// Reload every record from the store. A failed reload marks the view
    /// unloaded, so no synchronous gate admits from a stale snapshot. Loads
    /// apply in the order they started, and a control record never moves
    /// back to a lower revision or goes away: nothing deletes one, so a
    /// missing row was lost and says nothing about the account.
    pub async fn refresh(&self) -> Result<(), String> {
        let unavailable = |_| "account controls are unavailable".to_owned();
        let started = self.cache.loads_started.fetch_add(1, Ordering::AcqRel) + 1;
        let loaded = async {
            Ok::<_, String>((
                self.store.account_controls().await.map_err(unavailable)?,
                self.store.account_fences().await.map_err(unavailable)?,
            ))
        }
        .await;
        self.apply(started, loaded)
    }

    /// Apply one load in start order (see [`Self::refresh`]).
    fn apply(
        &self,
        started: u64,
        loaded: Result<(Vec<Control>, Vec<Fence>), String>,
    ) -> Result<(), String> {
        let mut applied = self.cache.load_applied.lock();
        if *applied > started {
            // A load that started later already applied a newer snapshot.
            return loaded.map(drop);
        }
        // A failed load also advances the watermark: no load that started
        // before it may restore availability, only a later successful one
        // (it may have missed a write the failed one was meant to see).
        *applied = started;
        let (controls, fences) = match loaded {
            Ok(loaded) => loaded,
            Err(error) => {
                self.cache.loaded.store(false, Ordering::Release);
                return Err(error);
            }
        };
        let mut cached = self.cache.controls.write();
        let mut next: HashMap<String, Control> = controls
            .into_iter()
            .map(|control| (control.account_id.clone(), control))
            .collect();
        let mut lost = false;
        for (account, current) in cached.iter() {
            let loaded = next.get(account).map(|loaded| loaded.revision);
            lost |= loaded.is_none();
            if loaded.is_none_or(|loaded| loaded < current.revision) {
                next.insert(account.clone(), current.clone());
            }
        }
        if lost && !self.cache.rows_lost.load(Ordering::Acquire) {
            tracing::error!("account records are gone from the store; the last known ones stay");
        }
        self.cache.rows_lost.store(lost, Ordering::Release);
        *cached = next;
        *self.cache.fences.write() = fences;
        self.cache.loaded.store(true, Ordering::Release);
        Ok(())
    }

    fn session_models(&self, session: &str) -> Vec<String> {
        let reported = self
            .env
            .worker(session)
            .and_then(|worker| worker.config_options)
            .and_then(|options| model_option(&options))
            .and_then(|value| value.as_str().map(str::to_owned));
        self.env
            .models(session)
            .into_iter()
            .chain(reported)
            .collect()
    }

    fn orchestrator_gate_error(&self, meta: &SessionMeta) -> Option<String> {
        if meta.provider != "antigravity" {
            return None;
        }
        let uses_orchestrator = self
            .session_models(&meta.id)
            .iter()
            .any(|model| policy::is_orchestrator_model(model));
        if !uses_orchestrator {
            return None;
        }
        if !policy::release_supports_m2_orchestrator(&meta.provider_version) {
            return Some(format!(
                "Antigravity Orchestrator models require Provider release >= {}",
                policy::M2_ORCHESTRATOR_SAFE_RELEASE
            ));
        }
        if !self.env.orchestrator_accepted(meta) {
            return Some(
                "Antigravity Orchestrator models require an explicit (account_id, agy_build) acceptance grant"
                    .to_owned(),
            );
        }
        None
    }

    /// The quota group a session's turns draw on, only when every model
    /// value the Controller holds for it (durable selection, last advertised
    /// value, the worker's reported options) is of one group: a selection the
    /// worker has not confirmed yet, or an unknown model, is no group.
    fn quota_group(&self, session: &str) -> Option<&'static str> {
        let mut groups = self
            .session_models(session)
            .into_iter()
            .map(|model| policy::quota_group(&model));
        let first = groups.next()??;
        groups.all(|group| group == Some(first)).then_some(first)
    }

    /// The quota group the gate decides `meta`'s next dispatch by.
    fn dispatch_group(&self, meta: &SessionMeta) -> Option<&'static str> {
        // Legacy Antigravity releases (< M2_ORCHESTRATOR_SAFE_RELEASE or unparseable)
        // continue running non-Orchestrator turns normally when AccountState::Ok
        // (zero-outage deploy), but fall back to conservative quota_group=None
        // so they park during any active scoped rate-limit hold (§7.3).
        let legacy_antigravity = meta.provider == "antigravity"
            && !policy::release_supports_m2_orchestrator(&meta.provider_version);
        if legacy_antigravity {
            None
        } else {
            self.quota_group(&meta.id)
        }
    }

    /// Why nothing is known yet about the account of `meta`: a restore is not
    /// dealt with, or a backend signal is still being recorded.
    fn unsettled(&self, meta: &SessionMeta) -> Option<&'static str> {
        if self.restore_open(meta) {
            return Some(wait_reason::CONTROLS_LOADING);
        }
        self.cache
            .signal_pending(meta.provider_account_id.as_str())
            .then_some(SIGNAL_PENDING)
    }

    fn gate(&self, meta: &SessionMeta) -> Gate {
        if let Some(reason) = self.unsettled(meta) {
            return Gate::Park(reason.into());
        }
        if let Some(reason) = self.orchestrator_gate_error(meta) {
            return Gate::Park(reason);
        }
        let control = self.cache.control(meta.provider_account_id.as_str());
        let admitted = !crate::provider_account::requires_service_admission(&meta.provider)
            || self.env.admitted(&meta.provider_account_id);
        let input = GateInput {
            admitted,
            control: control.as_ref(),
            quota_group: self.dispatch_group(meta),
            now_ms: self.env.now_ms(),
        };
        self.decide_quota(meta, &input)
    }

    /// Why a governed session's queue stays parked now, from the cache. The
    /// dispatcher rechecks against the store before anything is sent.
    pub fn parked_reason(&self, meta: &SessionMeta) -> Option<String> {
        if !governed(meta) {
            return None;
        }
        if !self.cache.loaded.load(Ordering::Acquire) {
            return Some(wait_reason::CONTROLS_LOADING.into());
        }
        match self.gate(meta) {
            Gate::Park(reason) => Some(reason),
            Gate::Proceed { .. } => None,
        }
    }

    /// Why the final handoff of a dispatch the gate admitted earlier must
    /// requeue its prompt now: a parked reason, or a rate limit that ended
    /// after that gate, which only the next dispatch's gate reconciles with
    /// the account's usage.
    pub fn handoff_reason(&self, meta: &SessionMeta) -> Option<String> {
        if let Some(reason) = self.parked_reason(meta) {
            return Some(reason);
        }
        matches!(
            self.gate(meta),
            Gate::Proceed {
                clears_rate_limit: true
            }
        )
        .then(|| wait_reason::LIMIT_ENDED.to_owned())
    }

    pub fn revival_gate(&self, meta: &SessionMeta) -> Result<(), String> {
        if !governed(meta) {
            return Ok(());
        }
        if !self.cache.loaded.load(Ordering::Acquire) {
            return Err(wait(wait_reason::CONTROLS_LOADING));
        }
        if let Some(reason) = self.unsettled(meta) {
            return Err(wait(reason));
        }
        if let Some(reason) = self.orchestrator_gate_error(meta) {
            return Err(wait(&reason));
        }
        let control = self.cache.control(meta.provider_account_id.as_str());
        let admitted = !crate::provider_account::requires_service_admission(&meta.provider)
            || self.env.admitted(&meta.provider_account_id);
        self.decide_revival(meta, admitted, control.as_ref())
            .map_err(|reason| wait(&reason))
    }

    /// Store the last known record of `account`, or of every one, where the
    /// store has lost it. Called under the writer lock and before a change, so
    /// that the change follows the lost revision instead of starting over.
    async fn put_back(&self, account: Option<&str>) -> Result<(), &'static str> {
        let known: Vec<Control> = {
            let controls = self.cache.controls.read();
            let known = controls
                .values()
                .filter(|control| account.is_none_or(|account| control.account_id == account));
            known.cloned().collect()
        };
        for control in &known {
            if let Err(error) = self.store.put_back_account_control(control).await {
                tracing::error!(
                    error = format!("{error:#}"),
                    "a lost account record stays lost"
                );
                return Err("unavailable");
            }
        }
        Ok(())
    }

    /// The Machines that may run units of `account`: those holding its
    /// sandbox (its native generations' credential Machines), portable
    /// replicas, and its sessions' runtime Machines. Execution targets never run account units
    /// and are not fenced. A failed lookup is an error, never an empty
    /// (unfenced) set.
    async fn account_machines(&self, account: &str) -> Result<Vec<String>, &'static str> {
        let mut machines: BTreeSet<String> = self
            .store
            .account_native_machines(account)
            .await
            .map_err(|_| "unavailable")?
            .into_iter()
            .collect();
        machines.extend(self.env.portable_machines(account)?);
        machines.extend(
            self.env
                .sessions()
                .into_iter()
                .filter(|meta| governed(meta) && meta.provider_account_id.as_str() == account)
                .map(|meta| meta.machine_id),
        );
        machines.remove("local");
        Ok(machines.into_iter().collect())
    }

    /// Move `control`'s account to `next`. Entering a unit-stopping state (or
    /// `force_stop`) queues a stop fence on every Machine of the account in
    /// the same transaction; returning to `ok` after a stop queues an admit
    /// fence. The state is durable before any Machine is asked anything.
    pub async fn enter(
        &self,
        control: &Control,
        next: AccountState,
        reason: &str,
        until_ms: Option<i64>,
        expected_revision: Option<i64>,
        force_stop: bool,
    ) -> Result<Control, &'static str> {
        let write = self.cache.writes.lock().await;
        self.put_back(Some(&control.account_id)).await?;
        let stopped = self
            .cache
            .account_fences(&control.account_id)
            .iter()
            .any(|fence| fence.action == AccountFenceAction::Stop);
        let action = if next.stops_units() || force_stop {
            Some(AccountFenceAction::Stop)
        } else if next == AccountState::Ok && stopped {
            Some(AccountFenceAction::Admit)
        } else {
            None
        };
        let machines = match action {
            Some(_) => self.account_machines(&control.account_id).await?,
            None => Vec::new(),
        };
        let holds = self.begin_quota_write(&control.account_id).await;
        let written = self
            .store
            .set_account_state(&StateChange {
                account_id: &control.account_id,
                owner_user_id: &control.owner_user_id,
                provider_id: &control.provider_id,
                state: next,
                reason,
                until_ms,
                expected_revision,
                fence: action.map(|action| (action, machines.as_slice())),
                now_ms: self.env.now_ms(),
            })
            .await
            .map_err(|_| "outcome_unknown")?
            .ok_or("revision_conflict")?;
        // An owner action forgets the limit. A dispatch that settled an ended
        // one settles the holds itself; every other write leaves them behind
        // this revision, so they no longer decide.
        if next == AccountState::Ok && reason != policy::outage::RATE_LIMIT_ENDED {
            self.change_quota_holds(|known| {
                known.reset(&control.account_id, self.env.now_ms(), written.revision)
            });
        } else if let Some(from) = expected_revision
            && matches!(next, AccountState::Ok | AccountState::RateLimited)
        {
            self.cache
                .quota_holds
                .lock()
                .advance(&control.account_id, from, written.revision);
        }
        // Lifting the kill switch cancels every logout target the Machines
        // were never asked, still under the writer lock (logout delivery
        // decides under it too), so no later block can fire it. Only a
        // written unblock does: a refused one leaves a valid logout intact.
        if control.state == AccountState::Blocked && next != AccountState::Blocked {
            self.cancel_undispatched_logouts(&control.account_id)
                .await?;
        }
        // Refreshed before the lock is released: every reader serialized
        // behind it sees this write.
        let _ = self.refresh().await;
        drop(holds);
        drop(write);
        // The usage views name a hold as the reason for old figures, and each state
        // that a scheduled reset waits for.
        let shown = |state: AccountState| state.stops_scheduled_resets();
        if control.state != next && (shown(control.state) || shown(next)) {
            self.env.account_changed(&control.owner_user_id);
        }
        tracing::info!(
            account = %control.account_id,
            state = next.as_str(),
            reason,
            "account control state changed"
        );
        self.run_fences();
        Ok(written)
    }

    /// Apply one backend signal of `account` atomically: the state change
    /// (compared with the stored state in the same transaction, so it never
    /// lowers a more severe state or replaces the owner's block) and its stop
    /// fences. A failure writes nothing.
    pub async fn raise(
        &self,
        account: &str,
        owner: &str,
        provider: &str,
        transition: &policy::Transition,
    ) -> Result<bool, &'static str> {
        let now = self.env.now_ms();
        let until = (transition.state == AccountState::RateLimited).then(|| {
            transition
                .until_ms
                .unwrap_or_else(|| now.saturating_add(policy::DEFAULT_RATE_LIMIT_MS))
        });
        let write = self.cache.writes.lock().await;
        self.put_back(Some(account)).await?;
        let holds = self.begin_quota_write(account).await;
        let machines = if transition.stop_units {
            self.account_machines(account).await?
        } else {
            Vec::new()
        };
        let written = self
            .store
            .raise_account_state(&crate::store::account_controls::Raise {
                account_id: account,
                owner_user_id: owner,
                provider_id: provider,
                state: (transition.state, &transition.reason, until),
                stop_units: transition.stop_units,
                machines: &machines,
                now_ms: self.env.now_ms(),
            })
            .await
            .map_err(|_| "outcome_unknown")?;
        let _ = self.refresh().await;
        // Still under the writer lock, so the holds follow commit order.
        if written {
            self.record_quota_refusal(account, transition, now, until);
        }
        drop(holds);
        drop(write);
        if written {
            tracing::info!(
                account,
                state = transition.state.as_str(),
                reason = transition.reason,
                "account control state raised by a backend signal"
            );
        }
        self.run_fences();
        Ok(written)
    }

    /// Every unit of the account is confirmed stopped on every Machine.
    pub fn stop_confirmed(&self, account: &str) -> bool {
        let fences = self.cache.account_fences(account);
        !fences.is_empty()
            && fences.iter().all(|fence| {
                fence.action == AccountFenceAction::Stop && fence.state == FenceState::Confirmed
            })
    }

    /// The account controls of the owner's account-controlled named accounts,
    /// for the provider-accounts read model.
    pub fn read_value(&self, accounts: &[(ProviderAccountId, String)]) -> Value {
        let sessions = self.env.sessions();
        let accounts = accounts
            .iter()
            .filter(|(id, provider)| {
                let kept = || keeps_holds(provider) || self.cache.control(id.as_str()).is_some();
                !id.is_default() && has_controls(provider) && kept()
            })
            .map(|(id, provider)| {
                let account = id.as_str();
                let control = self.cache.control(account);
                let requires_admission =
                    crate::provider_account::requires_service_admission(provider);
                let uncertain: Vec<Value> = Vec::new();
                json!({
                    "account_id": account,
                    "provider_id": provider,
                    "admitted": !requires_admission || self.env.admitted(id),
                    "requires_admission": requires_admission,
                    "supports_logout": requires_admission,
                    "state": control.as_ref().map_or("ok", |c| c.state.as_str()),
                    "reason": control.as_ref().map(|c| c.reason.clone()),
                    "until_ms": control.as_ref().and_then(|c| c.until_ms),
                    "updated_at_ms": control.as_ref().map(|c| c.updated_at_ms),
                    "revision": control.as_ref().map_or(0, |c| c.revision),
                    "quota_holds": self.quota_holds_value(account, control.as_ref()),
                    "fences": self.cache.account_fences(account).iter().map(|fence| json!({
                        "machine_id": fence.machine_id, "action": fence.action,
                        "state": fence.state, "detail": fence.detail,
                        "operation_id": fence.operation_id, "updated_at_ms": fence.updated_at_ms,
                    })).collect::<Vec<_>>(),
                    "stop_confirmed": self.stop_confirmed(account),
                    "uncertain_effects": uncertain,
                    "logout": self.logout_value(account),
                    "plan": plan::account_plan(&sessions, id),
                    "orchestrator_accepted_generations": if provider == "antigravity" {
                        self.env.orchestrator_accepted_generations(id)
                    } else {
                        Vec::new()
                    },
                })
            })
            .collect::<Vec<_>>();
        json!({"loaded": self.cache.loaded.load(Ordering::Acquire), "accounts": accounts})
    }
}

/// A control record for an account that has none yet.
fn initial(account: &str, owner: &str, provider: &str) -> Control {
    Control {
        account_id: account.to_owned(),
        owner_user_id: owner.to_owned(),
        provider_id: provider.to_owned(),
        state: AccountState::Ok,
        reason: String::new(),
        until_ms: None,
        updated_at_ms: 0,
        revision: 0,
    }
}

/// The `account_controls` member of the provider-accounts read model.
pub fn read_value(
    state: &Arc<AppState>,
    registry: &crate::store::provider_accounts::Registry,
) -> Value {
    let accounts: Vec<(ProviderAccountId, String)> = registry
        .accounts
        .iter()
        .map(|account| (account.id.clone(), account.provider_id.clone()))
        .collect();
    of(state).map_or_else(
        || json!({"loaded": false, "accounts": []}),
        |controls| controls.read_value(&accounts),
    )
}

#[cfg(test)]
mod tests;
