//! Owner-operated Machine browsers for named accounts (and the retained
//! browsers of retired legacy cards, `legacy`): admission (Service gate, enablement),
//! Machine selection, the lifecycle commands the owner may issue, durable
//! placements and the state read shared by HTTP and MCP. The display stream
//! itself is `viewer` and `machine_stream`.
//! See `docs/machine-browser.md`.

use super::*;
use crate::machine_control::ConnectionToken;
use crate::machine_protocol::MACHINE_BROWSER_PROTOCOL_VERSION;
use crate::machine_protocol::machine_browser::{
    Command, InstanceRef, Purpose, Reason, State as BrowserState, StateEvent, Viewport,
};
use crate::provider_account::ProviderAccountId;
use crate::store::provider_accounts::Account;
use crate::store::provider_accounts::browser_placements::Refusal;
use coordinator::Observed;
use placement::{capable_machines, machine_for};
use serde_json::{Value, json};

pub mod coordinator;
pub(crate) mod destination;
pub(super) mod families;
pub(crate) mod index;
pub mod legacy;
pub mod machine_stream;
#[cfg(test)]
pub(crate) mod navigate_tests;
mod network;
mod placement;
pub mod revocation;
pub mod shares;
pub mod viewer;

/// Unit start, snapshot restoration and launcher readiness.
pub(crate) const OPEN_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(150);
pub(crate) const COMMAND_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(20);
/// Graceful stop with a stop-time snapshot.
pub(crate) const HIBERNATE_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(45);
pub(crate) const RESET_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(60);
const QUERY_TIMEOUT: std::time::Duration = std::time::Duration::from_secs(5);

pub fn now_ms() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |elapsed| {
            i64::try_from(elapsed.as_millis()).unwrap_or(i64::MAX)
        })
}

pub(crate) fn request_id(prefix: &str) -> String {
    format!(
        "{prefix}-{}",
        crate::server::random_machine_token().unwrap_or_else(|_| now_ms().to_string())
    )
}

/// Routes the Machines' browser observations to the coordinator. They name
/// accounts, so the shared diagnostics history never consumes them.
pub fn install_observer(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    state
        .machine_control
        .set_browser_observer(Arc::new(move |connection, event| {
            if let Some(state) = weak.upgrade() {
                state.browsers.observe(connection, event);
            }
        }));
    let weak_results = Arc::downgrade(state);
    state
        .machine_control
        .set_browser_result_observer(Arc::new(move |connection, request_id| {
            weak_results
                .upgrade()
                .is_some_and(|state| state.browsers.settle_navigation_on(connection, request_id))
        }));
    shares::start_deletion_reconciler(state);
    placement::start(state);
}

/// What a browser operation needs beyond ownership of the account.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Authority {
    /// Start or drive a browser: open, attach, navigate, resize, snapshot.
    /// Needs the Service gate, an available account and its browser enabled.
    Launch,
    /// Stop a running browser. Always the owner's to do, so a closed gate
    /// or a disabled account never keeps an instance running.
    Stop,
    /// Delete the retained profile. Allowed while either gate is closed;
    /// refused only while the account is being revoked, whose own path
    /// deletes every profile.
    Reset,
}

/// Whose browser a key names: a named registry account, or the retained
/// browser of a retired legacy card (its own derived key), which can be
/// read, stopped and reset but never opened. The two never overlap.
#[derive(Clone, Debug)]
pub enum BrowserAccount {
    Named(Account),
    RetiredCard,
}

impl BrowserAccount {
    fn available(&self) -> bool {
        match self {
            Self::Named(account) => account.available(),
            Self::RetiredCard => false,
        }
    }

    fn browser_enabled(&self) -> bool {
        match self {
            Self::Named(account) => account.browser_enabled,
            Self::RetiredCard => false,
        }
    }

    /// A retired card is not revocable through the account registry.
    fn revoking(&self) -> bool {
        matches!(self, Self::Named(account) if account.revoking)
    }
}

/// A browser identity as the routes address it (`id`: a named account or
/// a legacy card key), resolved to the browser key it uses now (`key`): the
/// share's when the member is in one, else `id` itself. Authorization is
/// always the member's (`account`); the Machine only ever sees `key`.
#[derive(Clone, Debug)]
pub struct Resolved {
    pub owner: String,
    pub id: ProviderAccountId,
    pub account: BrowserAccount,
    pub key: ProviderAccountId,
    pub share: Option<shares::ShareView>,
}

impl Resolved {
    fn shared(&self) -> Option<&shares::ShareView> {
        self.share.as_ref()
    }

    /// An event as the member's card is shown it: the share key is reported
    /// as the member's own identity, so the owner's views and commands keep
    /// naming the card they were opened from.
    pub fn present(&self, event: &StateEvent) -> StateEvent {
        let mut event = event.clone();
        if event.instance.account_id == self.key {
            event.instance.account_id = self.id.clone();
        }
        event
    }

    /// The instance a member's command names, on the browser key.
    pub fn inbound(&self, instance: &InstanceRef) -> Result<InstanceRef, &'static str> {
        if instance.account_id != self.id {
            return Err("invalid_argument");
        }
        Ok(InstanceRef {
            account_id: self.key.clone(),
            ..instance.clone()
        })
    }

    /// The browser identity a member's card uses now: its own browser, or
    /// a share at a membership revision. A reset names the one observed.
    pub fn identity(&self) -> String {
        self.shared().map_or_else(
            || "own".to_owned(),
            |share| format!("share:{}:{}", share.share_id, share.revision),
        )
    }

    fn state_json(&self, machine_id: &str, event: &StateEvent) -> Value {
        let mut value = state_json(machine_id, &self.present(event));
        value["browser_identity"] = json!(self.identity());
        if let Some(share) = self.shared() {
            value["share"] = share.value(&self.owner);
        }
        value
    }
}

/// The owner's browser account. Resolved before any gate or Machine is
/// consulted, so another owner's account or card is indistinguishable from
/// none. The shared `default` identity names no single card and is refused,
/// and so is a share key: a share is reached only through a member's card.
async fn owned_account(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
) -> Result<Resolved, &'static str> {
    if account_id.is_default() {
        return Err("browser_key_required");
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(|_| "unavailable")?;
    let account = match registry
        .accounts
        .iter()
        .find(|account| &account.id == account_id)
    {
        Some(account) => BrowserAccount::Named(account.clone()),
        None if shares::is_share_key(state, owner, account_id).await? => {
            return Err("browser_member_required");
        }
        None if legacy::retained(state, owner, account_id).await? => BrowserAccount::RetiredCard,
        None => return Err("account_unavailable"),
    };
    // Defense-in-depth: a revoking account leaves shared browsers on
    // `BeginRevocation`, and its cleanup (`Authority::Stop`) always targets
    // its own browser key rather than any shared browser.
    let (key, share) = if account.revoking() {
        (account_id.clone(), None)
    } else {
        shares::resolve(state, owner, (account_id, &account), &registry).await?
    };
    Ok(Resolved {
        owner: owner.to_owned(),
        id: account_id.clone(),
        account,
        key,
        share,
    })
}

/// Machines holding the account's credentials: a named account's native
/// generations or vault Machines. A retired card has none.
async fn credential_machines(
    state: &AppState,
    owner: &str,
    (account_id, account): (&ProviderAccountId, &BrowserAccount),
) -> Result<Vec<String>, &'static str> {
    match account {
        BrowserAccount::Named(named) => {
            legacy::named_credential_machines(state, owner, account_id, &named.provider_id).await
        }
        BrowserAccount::RetiredCard => Ok(Vec::new()),
    }
}

pub fn gate_open(state: &AppState) -> bool {
    state
        .service_config
        .get(&crate::config::schema::ACCOUNT_MACHINE_BROWSER)
}

/// The authority check for an owned account, given the Service gate.
fn authorize_account(
    authority: Authority,
    gate_open: bool,
    account: &BrowserAccount,
) -> Result<(), &'static str> {
    match authority {
        Authority::Launch => {
            if !gate_open {
                return Err("machine_browser_not_enabled");
            }
            if !account.available() {
                return Err("account_unavailable");
            }
            if !account.browser_enabled() {
                return Err("browser_not_enabled");
            }
            Ok(())
        }
        Authority::Stop => Ok(()),
        Authority::Reset if account.revoking() => Err("account_revoking"),
        Authority::Reset => Ok(()),
    }
}

/// The member's authority over the browser its card uses now. A share has
/// no admission of its own: each member needs its own.
pub async fn authorize(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
    authority: Authority,
) -> Result<Resolved, &'static str> {
    let resolved = owned_account(state, owner, account_id).await?;
    authorize_account(authority, gate_open(state), &resolved.account)?;
    if let Some(share) = resolved.shared() {
        authorize_shared(authority, &resolved.account, share.blocked)?;
    }
    Ok(resolved)
}

/// What a member additionally needs to act on a share's browser: opening
/// or attaching needs a share that is not blocked (a family conflict, drift
/// or binding the Service refuses to share across); deleting
/// the profile the other members use takes the member's own browser
/// access (available, enabled); a member that was disabled lost its say.
/// Stopping stays the owner's to do, as for every browser.
fn authorize_shared(
    authority: Authority,
    account: &BrowserAccount,
    blocked: Option<&'static str>,
) -> Result<(), &'static str> {
    match authority {
        Authority::Launch if blocked.is_some() => Err(blocked.unwrap_or_default()),
        Authority::Reset if !account.available() || !account.browser_enabled() => {
            Err("browser_not_enabled")
        }
        _ => Ok(()),
    }
}

/// Whether the owner may start or drive a browser for the account:
/// ownership, the Service gate, the account's availability and its browser
/// enablement; with the browser key the card uses now.
pub async fn admit(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
) -> Result<Resolved, &'static str> {
    authorize(state, owner, account_id, Authority::Launch).await
}

/// The account's latest observation on each Machine, only while the
/// connection that reported it is still that Machine's current one.
pub fn current_observations(state: &AppState, account_id: &ProviderAccountId) -> Vec<Observed> {
    state
        .browsers
        .states_of(account_id.as_str())
        .into_iter()
        .filter(|observed| state.machine_control.is_current(&observed.connection))
        .collect()
}

/// The observation that best describes the account's browser across its
/// Machines: a running instance, else one still stopping, else the newest
/// answer.
fn preferred(observations: Vec<Observed>) -> Option<Observed> {
    let rank = |observed: &Observed| (observed.running(), observed.live());
    observations.into_iter().max_by(|left, right| {
        rank(left)
            .cmp(&rank(right))
            .then(left.observed_at.cmp(&right.observed_at))
    })
}

/// Exactly the named instance in a Machine's observation: no observation
/// is `browser_not_running`, another instance or incarnation there is
/// `browser_instance_changed`. Never another Machine's browser.
fn exact_instance(
    observed: Option<Observed>,
    instance: &InstanceRef,
) -> Result<Observed, &'static str> {
    let observed = observed.ok_or("browser_not_running")?;
    if observed.event.instance != *instance {
        return Err("browser_instance_changed");
    }
    Ok(observed)
}

/// The current observation of exactly the instance the owner is shown, on
/// the Machine the owner is shown. A newer browser of the same account on
/// another Machine is never substituted for it.
pub fn named_instance(
    state: &AppState,
    account_id: &ProviderAccountId,
    machine_id: &str,
    instance: &InstanceRef,
) -> Result<Observed, &'static str> {
    if instance.account_id != *account_id || instance.instance_id.is_empty() {
        return Err("invalid_argument");
    }
    exact_instance(
        state
            .browsers
            .state_on(machine_id, account_id.as_str())
            .filter(|observed| state.machine_control.is_current(&observed.connection)),
        instance,
    )
}

pub(crate) fn connection_for(
    state: &AppState,
    machine_id: &str,
) -> Result<ConnectionToken, &'static str> {
    let (connection, protocol) = state
        .machine_control
        .connection_protocol(machine_id)
        .ok_or("machine_unavailable")?;
    if protocol < MACHINE_BROWSER_PROTOCOL_VERSION {
        return Err("machine_unavailable");
    }
    Ok(connection)
}

/// Whether a pinned open may create the account's placement on `machine`:
/// the Machine holds the account's native credentials, or the account has
/// no placement and no admitted credential Machine.
fn first_machine_allowed(
    placements: &[crate::store::provider_accounts::browser_placements::Placement],
    native: &[String],
    machine: &str,
) -> bool {
    native.iter().any(|native| native == machine) || owner_chooses_machine(placements, native)
}

/// Whether the owner chooses the account's first browser Machine: it has no
/// placement and no admitted credential Machine.
fn owner_chooses_machine(
    placements: &[crate::store::provider_accounts::browser_placements::Placement],
    native: &[String],
) -> bool {
    placements.is_empty() && native.is_empty()
}

/// Stable per-account instance id: one browser per account and Machine.
pub(crate) fn instance_id(owner: &str, account_id: &ProviderAccountId, machine_id: &str) -> String {
    let digest = crate::admin::hex_sha256(
        format!("{owner}:{}:{machine_id}", account_id.as_str()).as_bytes(),
    );
    format!("b-{}", &digest[..24])
}

fn state_json(machine_id: &str, event: &StateEvent) -> Value {
    json!({"machine_id": machine_id, "state": event})
}

/// Ask a Machine for the account's browser. Its answer is authoritative,
/// including "nothing runs" (with how the browser last stopped, which the
/// Machine keeps for as long as it runs), and replaces the cached
/// observation. Bounded by `QUERY_TIMEOUT`; `None` when the Machine is
/// unreachable or did not answer.
pub async fn query_machine(
    state: &AppState,
    machine_id: &str,
    account_id: &ProviderAccountId,
) -> Option<StateEvent> {
    let connection = connection_for(state, machine_id).ok()?;
    let event = state
        .machine_control
        .browser_command(
            &connection,
            request_id("browser-query"),
            Command::Query {
                account_id: account_id.clone(),
            },
            QUERY_TIMEOUT,
        )
        .await
        .ok()?;
    state.browsers.record_authoritative(&connection, &event);
    Some(event)
}

/// The observation a state read reports: the named Machine's when it holds
/// a placement or an observation of the account (the panel keeps showing
/// the browser it displays), else the preferred one across Machines.
fn read_target(
    observations: Vec<Observed>,
    placements: &[crate::store::provider_accounts::browser_placements::Placement],
    machine: Option<&str>,
) -> (Option<String>, Option<Observed>) {
    let pinned = machine.filter(|machine| {
        placements
            .iter()
            .any(|placement| placement.machine_id == *machine)
            || observations
                .iter()
                .any(|observed| observed.machine_id == *machine)
    });
    match pinned {
        Some(machine) => (
            Some(machine.to_owned()),
            observations
                .into_iter()
                .find(|observed| observed.machine_id == machine),
        ),
        None => (None, preferred(observations)),
    }
}

/// Current browser state for the owner's account: a running instance
/// observed on its Machine's current connection, else the Machine's own
/// answer for the account's placement (a `stopping` is asked again, so an
/// unconfirmed exit or a pending inventory is not cached past its end). `machine` keeps the read on the Machine the
/// owner is shown while it still holds the account's browser. Readable
/// while the gates are closed, so the owner can still stop or reset what is
/// there.
pub async fn state_value(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
    machine: Option<&str>,
) -> Result<Value, &'static str> {
    let resolved = owned_account(state, owner, account_id).await?;
    let gate = authorize_account(Authority::Launch, gate_open(state), &resolved.account)
        .err()
        .or_else(|| resolved.shared().and_then(|share| share.blocked));
    let store = state.store.as_ref().ok_or("unavailable")?;
    let key = &resolved.key;
    let mut placements = store
        .browser_placements(owner, key)
        .await
        .map_err(|_| "unavailable")?;
    let (pinned, observed) = read_target(current_observations(state, key), &placements, machine);
    let mut native = credential_machines(state, owner, (account_id, &resolved.account)).await?;
    // A share is offered only what its gate admits: the chooser lists only
    // admitted Machines (none when the gate is unreadable), and a placed or
    // requested Machine that cannot host it now reports the refusal as the
    // read's admission, so no client offers an open the server refuses.
    let share_gate = network::gate(state, &resolved).await;
    if let Ok(gate) = &share_gate {
        native.retain(|m| gate.check(state, m).is_ok());
    }
    let pins = share_gate.as_ref().map_or(&[][..], network::Gate::pins);
    let choose = owner_chooses_machine(&placements, &native);
    let restricted: Vec<_> = placements.iter().filter(|row| {
        matches!(&share_gate, Ok(gate) if families::pinned_machine_allowed(state, gate.pins(), &row.machine_id).is_err())
    }).map(|row| row.machine_id.clone()).collect();
    let mut capable = capable_machines(&state.browsers, &state.machine_control, |machine| {
        connection_for(state, machine)
            .and_then(|connection| destination::policy(state, &connection))
            .is_ok()
            && share_gate
                .as_ref()
                .is_ok_and(|gate| gate.check(state, machine).is_ok())
    });
    if let Some(default) = destination::default_machine(state) {
        capable.sort_by_key(|row| row["machine_id"] != default);
    }
    // A live observation owns its admission. With no live browser, ask the
    // same selector as open instead of trusting the placement sort order.
    let live = observed.as_ref().filter(|o| o.running());
    let requested = pinned.as_deref().or(machine.filter(|_| choose));
    let (target, refusal) = match (&share_gate, live) {
        (Err(code), _) => (requested.map(str::to_owned), Some(*code)),
        (Ok(gate), Some(obs)) => {
            let refusal = gate
                .verify(state, &obs.connection, &obs.event)
                .err()
                .or_else(|| destination::reported(state, &obs.connection, &obs.event).err());
            (Some(obs.machine_id.clone()), refusal)
        }
        (_, None) if choose && requested.is_none() => (None, None),
        (Ok(check), None) => match machine_for(state, owner, &resolved, (requested, check)).await {
            Ok((target, _)) => (Some(target), None),
            Err(code) => (requested.map(str::to_owned), Some(code)),
        },
    };
    let gate = gate.or(refusal);
    for placement in &mut placements {
        placement.account_id = account_id.clone();
    }
    let pin = index::pinned_machine(state, pins);
    let guarded = capable
        .iter()
        .filter_map(|row| row["machine_id"].as_str())
        .chain(placements.iter().map(|p| p.machine_id.as_str()))
        .chain(target.as_deref())
        .chain(pin)
        .filter(|id| destination::guarded(state, id))
        .collect::<std::collections::BTreeSet<_>>();
    let mut value = json!({"machine_id": Value::Null, "state": Value::Null, "placements": placements, "admission": gate,
        "choose_machine": choose, "capable_machines": capable,
        "pinned": !pins.is_empty(), "pinned_machine": pin,
        "guarded_machines": guarded,
        "share": resolved.shared().map(|share| share.value(owner)), "browser_identity": resolved.identity(),
        "restricted_placements": restricted, "navigate_identity_fenced": true});
    if let Some(observed) =
        observed.filter(|o| o.running() || target.as_ref() == Some(&o.machine_id))
    {
        value["machine_id"] = json!(observed.machine_id);
        value["state"] = json!(resolved.present(&observed.event));
        if observed.running() {
            return Ok(value);
        }
    }
    if let Some(machine) = target
        && let Some(event) = query_machine(state, &machine, key).await
    {
        value["machine_id"] = json!(machine);
        value["state"] = json!(resolved.present(&event));
    }
    Ok(value)
}

/// Re-learn the browsers a reconnected Machine holds: every durable
/// placement on it is queried, so the cache reflects this connection only.
/// Until each is answered on this connection the placement stays unresolved
/// in the coordinator (memory reclaim selects no session meanwhile); a
/// Machine that cannot run browsers has none to resolve. Placements that
/// cannot be loaded leave the inventory unresolved (fail closed) and are
/// retried with backoff while this connection stays current.
/// Backoff for reloading a reconnected Machine's placements after a store
/// failure; the inventory stays unresolved until a load succeeds.
const PLACEMENT_RETRY_INITIAL: std::time::Duration = std::time::Duration::from_secs(1);
const PLACEMENT_RETRY_MAX: std::time::Duration = std::time::Duration::from_secs(30);

pub async fn refresh_placements(state: Arc<AppState>, connection: ConnectionToken) {
    let machine_id = connection.machine_id().to_owned();
    let Some(store) = state.store.as_ref() else {
        state.browsers.placements_loaded(&connection, []);
        return;
    };
    if connection_for(&state, &machine_id).is_err() {
        state.browsers.placements_loaded(&connection, []);
        return;
    }
    let mut backoff = PLACEMENT_RETRY_INITIAL;
    let placements = loop {
        // Standalone browsers (chg-9c8gx3) join the inventory under their
        // own keys, so reclaim treats a running one like an account browser.
        match store.browser_inventory_on_machine(&machine_id).await {
            Ok(placements) => break placements,
            Err(error) => {
                tracing::warn!(%error, machine = %machine_id, "browser placements not refreshed; retrying");
                tokio::time::sleep(backoff).await;
                if !state.machine_control.is_current(&connection) {
                    return;
                }
                backoff = (backoff * 2).min(PLACEMENT_RETRY_MAX);
            }
        }
    };
    state.browsers.placements_loaded(
        &connection,
        placements.iter().map(|(_, account_id)| account_id.clone()),
    );
    let owners: std::collections::BTreeSet<String> =
        placements.iter().map(|(owner, _)| owner.clone()).collect();
    for (owner, account_id) in placements {
        if !state.machine_control.is_current(&connection) {
            return;
        }
        let _ = query_machine(&state, &machine_id, &account_id).await;
        placement::reconcile(&state, &owner, &account_id, &machine_id, false).await;
    }
    // Reconcile any identity-bound navigations orphaned by a prior connection drop.
    shares::reconcile_orphaned_navigations(&state, Some(&machine_id)).await;
    // A share deleted while this Machine was away is revoked now.
    for owner in owners {
        shares::resume_deletions(&state, &owner).await;
    }
}

/// Dispatch an open behind its durable fence. The placement is committed
/// under the owner lock first, so a revocation either refuses this open or
/// captures its Machine; the account's lifecycle lock keeps a revocation's
/// command from overtaking the open on the wire. The placement stays
/// whatever the outcome: an unanswered open may have started a browser.
/// A disable that raced the open is honoured once the open answers. A
/// share's placement is admitted for the opening member, and a member that
/// lost its access meanwhile never stops the share's browser for the others.
/// The caller holds the browser key's lifecycle lock (`dispatch`) and then
/// the owner's share fence (`fence`), taken in that order and held from the
/// identity and gate checks through this admission, so no join or other
/// membership change lands in between. The policy the open names depends
/// only on the account and the connection. A share's `gate` is checked once
/// more against that connection right before the open leaves, so a Machine
/// that reconnected meanwhile is never opened on by its predecessor's
/// admission.
async fn dispatch_open(
    state: &AppState,
    owner: &str,
    (resolved, gate): (&Resolved, &network::Gate),
    (machine_id, connection): (&str, &ConnectionToken),
    (purpose, viewport): (Purpose, Viewport),
    (dispatch, fence): (
        tokio::sync::OwnedMutexGuard<()>,
        tokio::sync::OwnedMutexGuard<()>,
    ),
) -> Result<StateEvent, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let account_id = &resolved.key;
    let instance = instance_id(owner, account_id, machine_id);
    let network = gate.policy(state, connection)?;
    let admitted = match (
        resolved.shared(),
        shares::member_of(&resolved.id, &resolved.account),
    ) {
        (Some(share), Some(member)) => {
            store
                .admit_shared_browser_placement(
                    owner,
                    (&member, &share.share_id),
                    machine_id,
                    &instance,
                    now_ms(),
                )
                .await
        }
        (Some(_), None) => return Err("browser_share_changed"),
        (None, _) => {
            store
                .admit_browser_placement(owner, account_id, machine_id, &instance, now_ms())
                .await
        }
    };
    // The placement is committed for exactly the identity and Machine the
    // caller checked under the fence.
    drop(fence);
    admitted
        .map_err(|error| {
            tracing::warn!(%error, "browser placement not committed; open refused");
            "unavailable"
        })?
        .map_err(Refusal::code)?;
    let (current, inventory) = gate.selection(state, connection)?;
    if current != network {
        return Err("browser_machine_unavailable");
    }
    let (rx, pending) = state
        .machine_control
        .begin_browser_command_on_inventory(
            connection,
            &request_id("browser-open"),
            Command::Open {
                policy_variant: destination::before_open(state, connection, account_id)?,
                account_id: account_id.clone(),
                instance_id: instance,
                purpose,
                viewport,
                network,
            },
            inventory.as_ref(),
        )
        .map_err(|error| {
            tracing::warn!(%error, "browser open refused before enqueue");
            "browser_open_failed"
        })?;
    let event = crate::machine_control::MachineControl::await_browser_command(rx, OPEN_TIMEOUT)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "browser open failed");
            "browser_open_failed"
        })?;
    drop(pending);
    drop(dispatch);
    destination::reported(state, connection, &event)?;
    if let Some(revision) = event.profile_revision
        && let Err(error) = store
            .record_browser_profile_revision(owner, account_id, machine_id, revision)
            .await
    {
        tracing::warn!(%error, "browser profile revision not recorded");
    }
    // The recheck and any cleanup run under the owner's share fence, as
    // deferred hibernations do: no membership change (leaving the share
    // and reopening the own browser) lands between them, so the cleanup
    // never stops an instance that became authorized again.
    let fence = state.browsers.share_lock(owner);
    let _fence = fence.lock().await;
    let still = admit(state, owner, &resolved.id).await.and_then(|now| {
        if now.key == *account_id {
            Ok(())
        } else {
            Err("browser_share_changed")
        }
    });
    if let Err(code) = still {
        if post_open_cleanup(resolved.shared().is_some(), event.state) {
            state
                .browsers
                .cancel_viewer(machine_id, account_id.as_str());
            let request = request_id("browser-hibernate");
            hibernate_sent(machine_id, &event.instance, &request, code);
            let _ = state
                .machine_control
                .browser_command(
                    connection,
                    request,
                    Command::Hibernate {
                        instance: event.instance.clone(),
                    },
                    HIBERNATE_TIMEOUT,
                )
                .await;
        }
        return Err(code);
    }
    if matches!(
        event.state,
        BrowserState::Starting | BrowserState::Detached | BrowserState::Attached
    ) {
        if event.instance.account_id != *account_id
            || event.instance.instance_id != instance_id(owner, account_id, machine_id)
        {
            return Err("browser_instance_changed");
        }
        gate.verify(state, connection, &event)?;
    }
    Ok(event)
}

/// Whether an open whose member lost its access meanwhile stops what it
/// started: only the member's own browser, and only while it runs. A share's
/// browser serves its other members and is never stopped here.
fn post_open_cleanup(shared: bool, started: BrowserState) -> bool {
    !shared
        && matches!(
            started,
            BrowserState::Starting | BrowserState::Detached | BrowserState::Attached
        )
}

/// Open the account's browser as a tab on its Machine, or only on `machine`
/// when the caller names one.
///
/// `expected_browser` binds the open to the browser identity the caller
/// confirmed (a restart's reopen): a changed identity is refused
/// (`browser_identity_changed`) instead of opening another profile.
///
/// The browser key's lifecycle lock is taken first, then the owner's share
/// fence; the account is authorized again under both, and the share gate,
/// the Machine choice and the placement admission run under them. A key
/// that changed while the locks were awaited (the member joined or left a
/// share) is resolved again. No owner-wide fence is ever held while an
/// earlier open of the same key is in flight.
pub async fn open_tab(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
    viewport: Viewport,
    (machine, expected_browser): (Option<&str>, Option<&str>),
) -> Result<Value, &'static str> {
    viewport.validate().map_err(|_| "invalid_viewport")?;
    let mut key = authorize(state, owner, account_id, Authority::Launch)
        .await?
        .key;
    for _ in 0..OPEN_KEY_ATTEMPTS {
        let dispatch = state
            .browsers
            .lifecycle_lock(key.as_str())
            .lock_owned()
            .await;
        let fence = state.browsers.share_lock(owner).lock_owned().await;
        let resolved = authorize(state, owner, account_id, Authority::Launch).await?;
        if resolved.key != key {
            key = resolved.key;
            continue;
        }
        shares::expected_identity(expected_browser, &resolved)?;
        let gate = network::gate(state, &resolved).await?;
        let (machine_id, connection) =
            machine_for(state, owner, &resolved, (machine, &gate)).await?;
        let event = dispatch_open(
            state,
            owner,
            (&resolved, &gate),
            (&machine_id, &connection),
            (Purpose::Tab, viewport),
            (dispatch, fence),
        )
        .await?;
        return Ok(resolved.state_json(&machine_id, &event));
    }
    Err("browser_share_changed")
}

/// How often an open resolves its browser key again when a membership
/// change moved it while the open waited for its locks.
const OPEN_KEY_ATTEMPTS: usize = 3;

/// Forward one instance-scoped command to the named Machine, only while
/// that Machine still reports exactly the named instance and incarnation:
/// the command never reaches another Machine's browser of the same account
/// nor a newer incarnation the owner has not seen. The instance is named as
/// the member's card was shown it and commanded on the browser key. A
/// command that drives a share's browser (`Authority::Launch`) needs the
/// share's gate on the connection it travels on; owner cleanup does not.
pub use shares::{IdentityFence, expected_identity};

pub async fn instance_command(
    state: &AppState,
    owner: &str,
    (account_id, authority): (&ProviderAccountId, Authority),
    (machine_id, instance): (&str, &InstanceRef),
    identity_fence: IdentityFence<'_>,
    command: impl FnOnce(InstanceRef) -> Command,
    timeout: std::time::Duration,
) -> Result<Value, &'static str> {
    let fenced = !matches!(identity_fence, IdentityFence::None);
    let fence = fenced.then(|| state.browsers.share_lock(owner));
    let guard = match &fence {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let resolved = authorize(state, owner, account_id, authority).await?;
    shares::verify_identity_fence(
        state,
        owner,
        (account_id, machine_id),
        &resolved,
        identity_fence,
    )?;
    let instance = resolved.inbound(instance)?;
    let observed = named_instance(state, &resolved.key, machine_id, &instance)?;
    let gate = if authority == Authority::Launch {
        Some(network::gate(state, &resolved).await?)
    } else {
        None
    };
    let check = || match &gate {
        Some(gate) => gate.verify_target(
            state,
            &resolved,
            &observed.connection,
            &observed.event.instance,
        ),
        None => Ok(None),
    };
    let mut inventory = check()?;
    let command = command(instance);
    let track_navigation = fenced && matches!(&command, Command::Navigate { .. });
    let request = request_id("browser");
    if let Command::Hibernate { instance } = &command {
        hibernate_sent(&observed.machine_id, instance, &request, "owner_request");
    }
    if track_navigation {
        shares::begin_durable_navigation(state, owner, &resolved.key, &observed, &request).await?;
        // The durable insert can outlive the capability or incarnation
        // admitted above. Settle both fences if nothing can be dispatched.
        inventory = match check() {
            Ok(current) => current,
            Err(code) => {
                shares::clear_durable_navigation(state, &request).await;
                return Err(code);
            }
        };
    }
    let (rx, _pending) = match state.machine_control.begin_browser_command_on_inventory(
        &observed.connection,
        &request,
        command,
        inventory.as_ref(),
    ) {
        Ok(started) => started,
        Err(error) => {
            if track_navigation {
                shares::clear_durable_navigation(state, &request).await;
            }
            tracing::warn!(%error, "browser command failed before enqueue");
            return Err("browser_command_failed");
        }
    };
    drop(guard);
    let event = match crate::machine_control::MachineControl::await_browser_command(rx, timeout)
        .await
    {
        Ok(event) => {
            if track_navigation && event.state != BrowserState::Stopping {
                shares::clear_durable_navigation(state, &request).await;
            }
            event
        }
        Err(crate::machine_control::BrowserCommandError::Uncertain(error)) => {
            tracing::warn!(%error, request_id = %request, fenced = track_navigation, "browser command outcome uncertain; keeping navigation fence");
            return Err("browser_command_failed");
        }
        Err(crate::machine_control::BrowserCommandError::Definite(error)) => {
            if track_navigation {
                shares::clear_durable_navigation(state, &request).await;
            }
            tracing::warn!(%error, "browser command failed");
            return Err("browser_command_failed");
        }
    };
    Ok(resolved.state_json(&observed.machine_id, &event))
}

/// Whether the account holds a browser placement on the named Machine.
fn placed_on(
    placements: &[crate::store::provider_accounts::browser_placements::Placement],
    machine_id: &str,
) -> Result<(), &'static str> {
    if placements
        .iter()
        .any(|placement| placement.machine_id == machine_id)
    {
        Ok(())
    } else {
        Err("browser_not_placed")
    }
}

/// Delete the account's retained profile on the named Machine, the one the
/// owner is shown: profile revisions are per Machine, so the expected
/// revision is only ever checked against that Machine's profile and never
/// authorizes deleting another Machine's. The owner may do this while the
/// gates are closed; only the Machine's confirmation (`owner_request`) is
/// taken as "nothing runs and nothing is retained". From a member of a
/// share this resets the share's profile, the one the member uses; the
/// answer names the share and every member it affects.
pub async fn reset(
    state: &AppState,
    owner: &str,
    account_id: &ProviderAccountId,
    (machine_id, expected_profile_revision): (&str, u64),
    expected_browser: &str,
) -> Result<Value, &'static str> {
    // No membership change of this owner lands between the identity check
    // and the Machine's answer: the reset deletes the profile observed.
    let fence = state.browsers.share_lock(owner);
    let _fence = fence.lock().await;
    let resolved = authorize(state, owner, account_id, Authority::Reset).await?;
    if resolved.identity() != expected_browser {
        return Err("browser_identity_changed");
    }
    if resolved.shared().is_some()
        && shares::has_pending_navigation(state, owner, &resolved.key).await?
    {
        return Err("browser_navigation_pending");
    }
    let account_id = &resolved.key;
    let store = state.store.as_ref().ok_or("unavailable")?;
    placed_on(
        &store
            .browser_placements(owner, account_id)
            .await
            .map_err(|_| "unavailable")?,
        machine_id,
    )?;
    let connection = connection_for(state, machine_id)?;
    // A share's reset is fenced durably before it leaves: until its terminal
    // outcome is known (here, or by the reconciler after a timeout or a
    // restart) no membership change of the share commits.
    let operation = request_id("browser-reset");
    if let Some(share) = resolved.shared() {
        store
            .begin_share_reset(
                owner,
                (&share.share_id, share.revision),
                (machine_id, expected_profile_revision),
                (&operation, now_ms()),
            )
            .await
            .map_err(|_| "unavailable")??;
    }
    let event = state
        .machine_control
        .browser_command(
            &connection,
            operation.clone(),
            Command::Reset {
                account_id: account_id.clone(),
                expected_profile_revision,
            },
            RESET_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, "browser reset failed; a share's fence stays until reconciled");
            "browser_command_failed"
        })?;
    if reset_confirmed(&event) {
        state.browsers.record_authoritative(&connection, &event);
    }
    // Only a terminal outcome clears a share's fence; a reset the Machine
    // retained (failed with its fence raised) or could not start yet (busy)
    // stays fenced and is reconciled under the same operation id. This
    // reset's own confirmation makes the profile fresh: identities that had
    // left before it began no longer hold a family of it.
    if let Some(share) = resolved.shared() {
        if shares::reset_outcome(&event) == shares::ResetOutcome::Unsettled {
            tracing::info!(operation = %operation, "browser share reset unsettled; fence kept");
        } else {
            match store
                .finish_share_reset(
                    owner,
                    (&share.share_id, &operation),
                    reset_confirmed(&event),
                )
                .await
            {
                // The bindings changed: every open client re-reads accounts.
                Ok(Some(revision)) => {
                    state
                        .hub
                        .announce_preferences(owner, "provider_accounts", revision);
                }
                Ok(None) => {}
                Err(error) => {
                    tracing::warn!(%error, "browser share reset fence not cleared; the reconciler retries");
                }
            }
        }
    }
    if let Some(revision) = event.profile_revision
        && let Err(error) = store
            .record_browser_profile_revision(owner, account_id, machine_id, revision)
            .await
    {
        tracing::warn!(%error, "browser profile revision not recorded");
    }
    Ok(resolved.state_json(machine_id, &event))
}

/// A reset the Machine carried out: hibernated for the owner's request.
/// Busy, superseded and failed resets left whatever was there.
fn reset_confirmed(event: &StateEvent) -> bool {
    event.state == BrowserState::Hibernated && event.reason == Some(Reason::OwnerRequest)
}

/// Hibernate exactly the captured instance on the captured Machine, as
/// memory reclaim chose it: nothing is sent once that Machine reports the
/// instance gone, replaced or on another connection, and another Machine's
/// browser of the same account is never touched.
pub async fn hibernate_instance(
    state: &AppState,
    captured: &Observed,
) -> Result<Option<StateEvent>, String> {
    let account = captured.event.instance.account_id.as_str();
    let still = state
        .browsers
        .state_on(&captured.machine_id, account)
        .is_some_and(|current| {
            current.running()
                && current.connection.same(&captured.connection)
                && current.event.instance == captured.event.instance
                && state.machine_control.is_current(&current.connection)
        });
    if !still {
        return Ok(None);
    }
    send_hibernate(state, captured, "memory_reclaim")
        .await
        .map(Some)
}

async fn send_hibernate(
    state: &AppState,
    observed: &Observed,
    cause: &'static str,
) -> Result<StateEvent, String> {
    let request = request_id("browser-hibernate");
    hibernate_sent(
        &observed.machine_id,
        &observed.event.instance,
        &request,
        cause,
    );
    state
        .machine_control
        .browser_command(
            &observed.connection,
            request,
            Command::Hibernate {
                instance: observed.instance(),
            },
            HIBERNATE_TIMEOUT,
        )
        .await
}

/// Why the Controller asked a Machine to hibernate a browser; the Machine
/// logs the same request id with the stop it carried out.
pub(crate) fn hibernate_sent(
    machine_id: &str,
    instance: &InstanceRef,
    request: &str,
    cause: &'static str,
) {
    tracing::info!(event_name = signal_codes::SignalCode::BrowserHibernateRequested.as_str(), machine = %machine_id,
        browser_account = %instance.account_id.as_str(), browser_instance = %instance.instance_id,
        browser_request = %request, browser_cause = %cause, "browser hibernate requested");
}

fn error_status(code: &str) -> StatusCode {
    match code {
        "unavailable" => StatusCode::SERVICE_UNAVAILABLE,
        "human_required" => StatusCode::FORBIDDEN,
        "account_unavailable" | "browser_not_placed" => StatusCode::NOT_FOUND,
        "invalid_argument"
        | "invalid_viewport"
        | "browser_key_required"
        | "browser_member_required" => StatusCode::BAD_REQUEST,
        _ => StatusCode::CONFLICT,
    }
}

fn respond(result: Result<Value, &'static str>) -> Response {
    match result {
        Ok(value) => Json(value).into_response(),
        Err(code) => (error_status(code), Json(json!({"error":{"code":code}}))).into_response(),
    }
}

fn dataset_ok(state: &AppState, auth: &AuthenticatedProductRequest, dataset: Option<&str>) -> bool {
    dataset.is_none_or(|dataset| sync_dataset::matches(&state.service_id, &auth.principal, dataset))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct OpenBody {
    dataset: Option<String>,
    width: u32,
    height: u32,
    scale: u8,
    /// Open only on this Machine.
    machine_id: Option<String>,
    /// Open only while the card still uses this browser identity
    /// (`browser_identity`), as a restart's reopen does.
    expected_browser: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct InstanceBody {
    dataset: Option<String>,
    machine_id: String,
    instance: InstanceRef,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct NavigateBody {
    dataset: Option<String>,
    machine_id: String,
    instance: InstanceRef,
    url: String,
    /// When present, the Machine navigates only while this attachment is
    /// the instance's current one (a quick link bound to its viewer).
    attachment_id: Option<String>,
    /// When present, navigate only while the card still uses this browser
    /// identity (`browser_identity`), checked under the owner's share fence.
    expected_browser: Option<String>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResizeBody {
    dataset: Option<String>,
    machine_id: String,
    instance: InstanceRef,
    attachment_id: String,
    width: u32,
    height: u32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ResetBody {
    #[serde(default)]
    retire_placement: bool,
    dataset: Option<String>,
    machine_id: String,
    expected_profile_revision: u64,
    /// The browser identity the caller observed (`browser_identity`).
    expected_browser: String,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StateQuery {
    machine_id: Option<String>,
}

pub async fn http_state(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Query(query): Query<StateQuery>,
) -> Response {
    respond(
        state_value(
            &state,
            &auth.principal.user_id,
            &account,
            query.machine_id.as_deref(),
        )
        .await,
    )
}

pub async fn http_open(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<OpenBody>,
) -> Response {
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    respond(
        open_tab(
            &state,
            &auth.principal.user_id,
            &account,
            Viewport {
                width: body.width,
                height: body.height,
                scale: body.scale,
            },
            (body.machine_id.as_deref(), body.expected_browser.as_deref()),
        )
        .await,
    )
}

pub async fn http_navigate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<NavigateBody>,
) -> Response {
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    if crate::machine_protocol::machine_browser::validate_url(&body.url).is_err() {
        return respond(Err("invalid_argument"));
    }
    let attachment_fence = body.attachment_id.clone();
    let identity_fence = match (
        body.expected_browser.as_deref(),
        attachment_fence.as_deref(),
    ) {
        (Some(expected), _) => IdentityFence::Expected(expected),
        (None, Some(attachment_id)) => IdentityFence::Attachment(attachment_id),
        (None, None) => IdentityFence::UnboundNavigate,
    };
    respond(
        instance_command(
            &state,
            &auth.principal.user_id,
            (&account, Authority::Launch),
            (&body.machine_id, &body.instance),
            identity_fence,
            |instance| Command::Navigate {
                instance,
                url: body.url,
                attachment_id: body.attachment_id,
            },
            COMMAND_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_resize(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<ResizeBody>,
) -> Response {
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    respond(
        instance_command(
            &state,
            &auth.principal.user_id,
            (&account, Authority::Launch),
            (&body.machine_id, &body.instance),
            IdentityFence::None,
            |instance| Command::Resize {
                instance,
                attachment_id: body.attachment_id,
                width: body.width,
                height: body.height,
            },
            COMMAND_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_snapshot(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<InstanceBody>,
) -> Response {
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    respond(
        instance_command(
            &state,
            &auth.principal.user_id,
            (&account, Authority::Launch),
            (&body.machine_id, &body.instance),
            IdentityFence::None,
            |instance| Command::Snapshot { instance },
            HIBERNATE_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_hibernate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<InstanceBody>,
) -> Response {
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    respond(
        instance_command(
            &state,
            &auth.principal.user_id,
            (&account, Authority::Stop),
            (&body.machine_id, &body.instance),
            IdentityFence::None,
            |instance| Command::Hibernate { instance },
            HIBERNATE_TIMEOUT,
        )
        .await,
    )
}

pub async fn http_reset(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(account): Path<ProviderAccountId>,
    Json(body): Json<ResetBody>,
) -> Response {
    if let Some(refusal) = auth.account_write_refusal() {
        return refusal;
    }
    if !dataset_ok(&state, &auth, body.dataset.as_deref()) {
        return respond(Err("dataset_changed"));
    }
    if body.retire_placement {
        return respond(placement::retire(&state, &auth.principal.user_id, &account, &body).await);
    }
    respond(
        reset(
            &state,
            &auth.principal.user_id,
            &account,
            (&body.machine_id, body.expected_profile_revision),
            &body.expected_browser,
        )
        .await,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn retained_card_placement_matrix() {
        use crate::store::{
            provider_accounts::{browser_placements::Placement, legacy_cards},
            standalone_browsers,
        };
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = navigate_tests::fixture_state(dir.path()).await;
        let owner = "owner";
        for (id, card) in [
            (legacy_cards::browser_key(owner, "anthropic"), true),
            (legacy_cards::browser_key("other", "anthropic"), false),
            (standalone_browsers::browser_key(owner, "brw-abc123"), false),
        ] {
            assert_eq!(
                owned_account(&state, owner, &id).await.err(),
                Some("account_unavailable")
            );
            store
                .upsert_browser_placement(
                    owner,
                    &Placement {
                        account_id: id.clone(),
                        machine_id: "alpha".into(),
                        instance_id: "b-1".into(),
                        profile_revision: 1,
                        last_open_ms: 1,
                    },
                )
                .await
                .unwrap();
            assert_eq!(owned_account(&state, owner, &id).await.is_ok(), card);
            assert!(owned_account(&state, "other", &id).await.is_err());
            for authority in [Authority::Stop, Authority::Reset] {
                assert_eq!(authorize(&state, owner, &id, authority).await.is_ok(), card);
            }
            assert!(admit(&state, owner, &id).await.is_err());
        }
        // Reproduce a pre-retirement adoption in the isolated fixture.
        let fresh = navigate_tests::add_account(&store, "c", "claude-code", "Claude").await;
        let claude = legacy_cards::browser_key(owner, "anthropic");
        store.execute_for_test(&format!(
            "UPDATE provider_account_registries SET value=replace(value,'{}','{}') WHERE owner_user_id='owner'", fresh.as_str(),claude.as_str()
        )).await.unwrap();
        let adopted = admit(&state, owner, &claude).await.unwrap();
        assert!(matches!(adopted.account, BrowserAccount::Named(_)));
        let codex = navigate_tests::add_account(&store, "o", "codex", "Codex").await;
        navigate_tests::bind_anthropic_share(&store, &claude, &codex).await;
        let member = owned_account(&state, owner, &codex).await.unwrap();
        assert!(member.shared().is_some());
        assert_eq!(
            owned_account(&state, owner, &member.key).await.err(),
            Some("browser_member_required")
        );
    }

    #[tokio::test]
    async fn pinned_account_browser_placement_matrix() {
        for pins in [vec![], vec!["claude-code=alpha".to_owned()]] {
            let dir = tempfile::tempdir().unwrap();
            let (state, store) = navigate_tests::restricted_state(dir.path(), &pins).await;
            let id = navigate_tests::add_account(&store, "add", "claude-code", "Test").await;
            let resolved = admit(&state, "owner", &id).await.unwrap();
            let gate = network::gate(&state, &resolved).await.unwrap();
            for machine in ["alpha", "beta"] {
                let connection = state.machine_control.install(
                    machine.into(),
                    "epoch".into(),
                    false,
                    crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                    tokio::sync::mpsc::unbounded_channel().0,
                );
                state
                    .browsers
                    .connected(&connection, Some(navigate_tests::ipv4_cap()));
                let result = machine_for(&state, "owner", &resolved, (Some(machine), &gate)).await;
                if machine == "alpha" && !pins.is_empty() {
                    assert!(result.is_ok());
                } else {
                    assert_eq!(result.err(), Some(families::RESTRICTED));
                }
            }
            let read = state_value(&state, "owner", &id, None).await.unwrap();
            assert_eq!(
                read["capable_machines"].as_array().unwrap().len(),
                pins.len()
            );
        }
    }

    #[tokio::test]
    async fn retire_placement_removes_row_only_on_revocation_evidence() {
        use crate::store::provider_accounts::browser_placements::Placement;
        let dir = tempfile::tempdir().unwrap();
        let (state, store) = navigate_tests::fixture_state(dir.path()).await;
        let id = navigate_tests::add_account(&store, "add", "claude-code", "Test").await;
        let (instance, _) = two_machine_browsers(&state.machine_control, &state.browsers, &id);
        let row = Placement {
            account_id: id.clone(),
            machine_id: "alpha".into(),
            instance_id: instance.instance_id,
            profile_revision: 2,
            last_open_ms: 1,
        };
        store.upsert_browser_placement("owner", &row).await.unwrap();
        let observed = state.browsers.state_on("alpha", id.as_str()).unwrap();
        let mut event = observed.event;
        event.state = BrowserState::Hibernated;
        for (reason, revision) in [
            (Some(Reason::Busy), 3),
            (Some(Reason::Failed), 3),
            (Some(Reason::OwnerRequest), 3),
            (None, 2),
            (Some(Reason::Revoked), 2),
        ] {
            event.reason = reason;
            event.profile_revision = Some(revision);
            assert!(
                placement::commit(
                    &state,
                    "owner",
                    &row,
                    row.profile_revision,
                    &observed.connection,
                    &event
                )
                .await
                .is_err()
            );
            assert_eq!(
                store.browser_placements("owner", &id).await.unwrap(),
                vec![row.clone()]
            );
        }
        event.profile_revision = Some(3);
        placement::commit(
            &state,
            "owner",
            &row,
            row.profile_revision,
            &observed.connection,
            &event,
        )
        .await
        .unwrap();
        assert!(
            store
                .browser_placements("owner", &id)
                .await
                .unwrap()
                .is_empty()
        );
    }

    #[test]
    fn instance_ids_are_stable_per_owner_account_and_machine() {
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let first = instance_id("owner", &account, "ovh");
        assert_eq!(first, instance_id("owner", &account, "ovh"));
        assert_ne!(first, instance_id("other", &account, "ovh"));
        assert_ne!(first, instance_id("owner", &account, "hawk"));
        assert!(first.starts_with("b-") && first.len() == 26);
        assert!(
            first
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || byte == b'-')
        );
    }

    fn account(enabled: bool, revoking: bool, browser_enabled: bool) -> BrowserAccount {
        BrowserAccount::Named(Account {
            id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
            provider_id: "claude-code".into(),
            label: "Test".into(),
            enabled,
            revoking,
            identity_fingerprint: None,
            admission_revision: None,
            browser_enabled,
            portable_credentials: false,
        })
    }

    #[test]
    fn a_retired_card_browser_can_be_stopped_and_reset_but_never_opened() {
        let retired = BrowserAccount::RetiredCard;
        for gate in [true, false] {
            assert_eq!(
                authorize_account(Authority::Launch, gate, &retired),
                Err(if gate {
                    "account_unavailable"
                } else {
                    "machine_browser_not_enabled"
                })
            );
            assert_eq!(authorize_account(Authority::Stop, gate, &retired), Ok(()));
            assert_eq!(authorize_account(Authority::Reset, gate, &retired), Ok(()));
        }
        // Retired cards are never revoked through the registry.
        assert!(!retired.revoking());
        assert_eq!(
            error_status("browser_key_required"),
            StatusCode::BAD_REQUEST
        );
    }

    #[test]
    fn every_card_and_named_account_has_its_own_instance_on_a_machine() {
        use crate::store::provider_accounts::legacy_cards;
        let named: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let mut keys = vec![named];
        for card in ["anthropic", "deepseek", "openai", "xai"] {
            keys.push(legacy_cards::browser_key("owner", card));
        }
        let instances: std::collections::BTreeSet<String> = keys
            .iter()
            .map(|key| instance_id("owner", key, "ovh"))
            .collect();
        assert_eq!(instances.len(), keys.len());
        let distinct: std::collections::BTreeSet<&ProviderAccountId> = keys.iter().collect();
        assert_eq!(distinct.len(), keys.len());
    }

    #[test]
    fn cleanup_stays_with_the_owner_while_launch_admission_is_closed() {
        let admitted = account(true, false, true);
        assert_eq!(
            authorize_account(Authority::Launch, true, &admitted),
            Ok(())
        );
        let closed = [
            (false, admitted.clone(), "machine_browser_not_enabled"),
            (true, account(true, false, false), "browser_not_enabled"),
            (true, account(false, false, true), "account_unavailable"),
        ];
        for (gate, account, code) in closed {
            assert_eq!(
                authorize_account(Authority::Launch, gate, &account),
                Err(code)
            );
            // Stopping and deleting what is retained stay possible.
            assert_eq!(authorize_account(Authority::Stop, gate, &account), Ok(()));
            assert_eq!(authorize_account(Authority::Reset, gate, &account), Ok(()));
        }
        // A revocation deletes every profile itself; stopping stays allowed.
        let revoking = account(false, true, true);
        assert_eq!(
            authorize_account(Authority::Reset, true, &revoking),
            Err("account_revoking")
        );
        assert_eq!(authorize_account(Authority::Stop, false, &revoking), Ok(()));
    }

    #[test]
    fn only_a_carried_out_reset_is_confirmed() {
        let event = |reason| StateEvent {
            policy_variant: None,
            request_id: Some("r".into()),
            instance: InstanceRef {
                account_id: uuid::Uuid::new_v4().to_string().try_into().unwrap(),
                instance_id: String::new(),
                incarnation: 0,
            },
            state: BrowserState::Hibernated,
            reason,
            geometry: None,
            scale: None,
            deadline_ms: None,
            attachment_id: None,
            snapshot_generation: None,
            snapshot_at_ms: None,
            profile_revision: Some(3),
            network: None,
            unsaved_state_lost: false,
            observed_at_ms: 1,
        };
        assert!(reset_confirmed(&event(Some(Reason::OwnerRequest))));
        for reason in [
            None,
            Some(Reason::Superseded),
            Some(Reason::Busy),
            Some(Reason::Failed),
        ] {
            assert!(!reset_confirmed(&event(reason)));
        }
    }

    #[test]
    fn the_preferred_observation_is_the_running_instance() {
        let control = crate::machine_control::MachineControl::default();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let observed = |machine: &str, state| Observed {
            machine_id: machine.into(),
            connection: control.install(
                machine.into(),
                "epoch".into(),
                false,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                tokio::sync::mpsc::unbounded_channel().0,
            ),
            event: StateEvent {
                policy_variant: None,
                request_id: None,
                instance: InstanceRef {
                    account_id: account.clone(),
                    instance_id: format!("b-{machine}"),
                    incarnation: 1,
                },
                state,
                reason: None,
                geometry: None,
                scale: None,
                deadline_ms: None,
                attachment_id: None,
                snapshot_generation: None,
                snapshot_at_ms: None,
                profile_revision: Some(1),
                network: None,
                unsaved_state_lost: false,
                observed_at_ms: 1,
            },
            observed_at: std::time::Instant::now(),
        };
        let running = observed("alpha", BrowserState::Detached);
        let stopping = observed("beta", BrowserState::Stopping);
        let hibernated = observed("gamma", BrowserState::Hibernated);
        let pick = |list: Vec<Observed>| preferred(list).map(|observed| observed.machine_id);
        assert_eq!(
            pick(vec![hibernated.clone(), running.clone(), stopping.clone()]),
            Some("alpha".to_owned())
        );
        assert_eq!(
            pick(vec![hibernated.clone(), stopping]),
            Some("beta".to_owned())
        );
        assert_eq!(pick(vec![hibernated]), Some("gamma".to_owned()));
        assert_eq!(pick(Vec::new()), None);
    }

    pub(super) fn two_machine_browsers(
        control: &crate::machine_control::MachineControl,
        coordinator: &coordinator::Coordinator,
        account: &ProviderAccountId,
    ) -> (InstanceRef, InstanceRef) {
        let mut refs = Vec::new();
        for (machine, observed_at_ms) in [("alpha", 1), ("beta", 2)] {
            let connection = control.install(
                machine.into(),
                "epoch".into(),
                false,
                crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
                tokio::sync::mpsc::unbounded_channel().0,
            );
            coordinator.connected(&connection, None);
            let instance = InstanceRef {
                account_id: account.clone(),
                instance_id: format!("b-{machine}"),
                incarnation: 1,
            };
            coordinator.observe(
                &connection,
                &crate::machine_protocol::machine_browser::Event::State(StateEvent {
                    policy_variant: None,
                    request_id: None,
                    instance: instance.clone(),
                    state: BrowserState::Detached,
                    reason: None,
                    geometry: None,
                    scale: None,
                    deadline_ms: None,
                    attachment_id: None,
                    snapshot_generation: None,
                    snapshot_at_ms: None,
                    // Profile revisions are per Machine and often equal.
                    profile_revision: Some(4),
                    network: None,
                    unsaved_state_lost: false,
                    observed_at_ms,
                }),
            );
            refs.push(instance);
        }
        let beta = refs.pop().unwrap();
        (refs.pop().unwrap(), beta)
    }

    #[test]
    fn instance_commands_bind_the_named_machine_and_instance() {
        let control = crate::machine_control::MachineControl::default();
        let coordinator = coordinator::Coordinator::default();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let (alpha, beta) = two_machine_browsers(&control, &coordinator, &account);
        // Beta reported last and is what an unpinned read would show ...
        assert_eq!(
            preferred(coordinator.states_of(account.as_str())).map(|observed| observed.machine_id),
            Some("beta".to_owned())
        );
        // ... yet a command naming alpha's instance reaches alpha only.
        let named = exact_instance(coordinator.state_on("alpha", account.as_str()), &alpha);
        assert_eq!(named.unwrap().machine_id, "alpha");
        assert_eq!(
            exact_instance(coordinator.state_on("alpha", account.as_str()), &beta).err(),
            Some("browser_instance_changed")
        );
        let restarted = InstanceRef {
            incarnation: 2,
            ..alpha.clone()
        };
        assert_eq!(
            exact_instance(coordinator.state_on("alpha", account.as_str()), &restarted).err(),
            Some("browser_instance_changed")
        );
        assert_eq!(
            exact_instance(coordinator.state_on("gamma", account.as_str()), &alpha).err(),
            Some("browser_not_running")
        );
        assert_eq!(
            error_status("browser_instance_changed"),
            StatusCode::CONFLICT
        );
    }

    #[test]
    fn reads_and_resets_stay_on_the_named_machine() {
        let control = crate::machine_control::MachineControl::default();
        let coordinator = coordinator::Coordinator::default();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        two_machine_browsers(&control, &coordinator, &account);
        let placement =
            |machine: &str| crate::store::provider_accounts::browser_placements::Placement {
                account_id: account.clone(),
                machine_id: machine.into(),
                instance_id: format!("b-{machine}"),
                profile_revision: 4,
                last_open_ms: 1,
            };
        let placements = vec![placement("alpha"), placement("beta"), placement("gamma")];
        let read = |machine| {
            let (pinned, observed) = read_target(
                coordinator.states_of(account.as_str()),
                &placements,
                machine,
            );
            (pinned, observed.map(|observed| observed.machine_id))
        };
        assert_eq!(
            read(Some("alpha")),
            (Some("alpha".to_owned()), Some("alpha".to_owned()))
        );
        assert_eq!(read(None), (None, Some("beta".to_owned())));
        // A placed Machine without an observation is queried, not replaced.
        assert_eq!(read(Some("gamma")), (Some("gamma".to_owned()), None));
        // A Machine holding nothing of the account falls back to the preferred one.
        assert_eq!(read(Some("delta")), (None, Some("beta".to_owned())));
        // A reset names its Machine; one without the account's profile is refused.
        assert_eq!(placed_on(&placements, "alpha"), Ok(()));
        assert_eq!(placed_on(&placements, "delta"), Err("browser_not_placed"));
        // A pinned open may create a placement only where the account's
        // credentials live, or anywhere for an account with neither yet.
        assert!(!first_machine_allowed(&placements, &[], "delta"));
        assert!(first_machine_allowed(
            &placements,
            &["delta".to_owned()],
            "delta"
        ));
        assert!(first_machine_allowed(&[], &[], "delta"));
        assert!(!first_machine_allowed(&[], &["gamma".to_owned()], "delta"));
        assert_eq!(error_status("browser_not_placed"), StatusCode::NOT_FOUND);
        // The state read offers the choice exactly then.
        assert!(owner_chooses_machine(&[], &[]));
        assert!(!owner_chooses_machine(&placements, &[]));
        assert!(!owner_chooses_machine(&[], &["gamma".to_owned()]));
    }

    #[test]
    fn only_connected_capable_machines_are_offered_for_a_first_open() {
        let control = crate::machine_control::MachineControl::default();
        let coordinator = coordinator::Coordinator::default();
        let capability = |available| crate::machine_protocol::machine_browser::Capability {
            guarded_policy: None,
            plugin_id: "machine-browser".into(),
            plugin_version: "1.0.1".into(),
            generation_digest: "digest".into(),
            available,
            reason: None,
            max_instances: 2,
            supports_ipv4_only: None,
            network: None,
        };
        let mut connections = Vec::new();
        for (machine, protocol, available) in [
            ("zulu", MACHINE_BROWSER_PROTOCOL_VERSION, Some(true)),
            ("alpha", MACHINE_BROWSER_PROTOCOL_VERSION, Some(true)),
            (
                "host-requirements",
                MACHINE_BROWSER_PROTOCOL_VERSION,
                Some(false),
            ),
            ("no-plugin", MACHINE_BROWSER_PROTOCOL_VERSION, None),
            ("old", MACHINE_BROWSER_PROTOCOL_VERSION - 1, Some(true)),
        ] {
            let connection = control.install(
                machine.into(),
                "epoch".into(),
                false,
                protocol,
                tokio::sync::mpsc::unbounded_channel().0,
            );
            coordinator.connected(&connection, available.map(capability));
            connections.push(connection);
        }
        assert_eq!(
            capable_machines(&coordinator, &control, |_| true),
            vec![
                json!({"machine_id": "alpha"}),
                json!({"machine_id": "zulu"})
            ]
        );
        // A disconnected Machine is no longer offered.
        coordinator.disconnected(&connections[0]);
        assert_eq!(
            capable_machines(&coordinator, &control, |_| true),
            vec![json!({"machine_id": "alpha"})]
        );
    }

    #[test]
    fn a_queried_stopping_unit_is_never_absent() {
        let control = crate::machine_control::MachineControl::default();
        let coordinator = coordinator::Coordinator::default();
        let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let (alpha, _) = two_machine_browsers(&control, &coordinator, &account);
        let connection = coordinator
            .state_on("alpha", account.as_str())
            .unwrap()
            .connection;
        // The Machine answers a query for a restart-retained unit whose exit
        // is unconfirmed with `stopping`, not an empty `hibernated`.
        let mut stopping = coordinator
            .state_on("alpha", account.as_str())
            .unwrap()
            .event;
        stopping.state = BrowserState::Stopping;
        stopping.observed_at_ms = 10;
        coordinator.record_authoritative(&connection, &stopping);
        let observed = coordinator.state_on("alpha", account.as_str()).unwrap();
        assert!(observed.live() && !observed.running());
        assert_eq!(observed.event.instance, alpha);
        // Placements still find it, and nothing reports it as gone.
        assert_eq!(
            read_target(coordinator.states_of(account.as_str()), &[], Some("alpha"))
                .1
                .map(|observed| observed.event.state),
            Some(BrowserState::Stopping)
        );
        // Memory reclaim neither hibernates it again nor counts it exited.
        assert!(coordinator.running_on("alpha").is_empty());
        // A stray empty answer cannot hide it either; only its own terminal
        // hibernation (or an authoritative absence) does.
        let mut empty = stopping.clone();
        empty.state = BrowserState::Hibernated;
        empty.instance.instance_id = String::new();
        empty.instance.incarnation = 0;
        coordinator.observe(
            &connection,
            &crate::machine_protocol::machine_browser::Event::State(empty),
        );
        assert!(
            coordinator
                .state_on("alpha", account.as_str())
                .unwrap()
                .live()
        );
        // An unconfirmed unit of unknown owner, or a pending inventory: the
        // Machine answers `stopping`/`busy` naming no instance. It is not
        // absent, a stray empty answer cannot hide it, and it is never a
        // target for an instance command or an attachment.
        let mut unknown = stopping;
        unknown.instance.instance_id = String::new();
        unknown.instance.incarnation = 0;
        unknown.reason = Some(Reason::Busy);
        unknown.observed_at_ms = 20;
        coordinator.record_authoritative(&connection, &unknown);
        let observed = coordinator.state_on("alpha", account.as_str()).unwrap();
        assert!(observed.live() && !observed.running());
        assert!(coordinator.running_on("alpha").is_empty());
        let mut stray = unknown.clone();
        stray.state = BrowserState::Hibernated;
        stray.reason = None;
        coordinator.observe(
            &connection,
            &crate::machine_protocol::machine_browser::Event::State(stray),
        );
        assert_eq!(
            coordinator
                .state_on("alpha", account.as_str())
                .unwrap()
                .event
                .state,
            BrowserState::Stopping
        );
        assert_eq!(
            exact_instance(coordinator.state_on("alpha", account.as_str()), &alpha).err(),
            Some("browser_instance_changed")
        );
    }

    #[test]
    fn error_codes_map_to_their_http_status() {
        assert_eq!(error_status("unavailable"), StatusCode::SERVICE_UNAVAILABLE);
        assert_eq!(error_status("account_unavailable"), StatusCode::NOT_FOUND);
        assert_eq!(error_status("invalid_viewport"), StatusCode::BAD_REQUEST);
        assert_eq!(
            error_status("machine_browser_not_enabled"),
            StatusCode::CONFLICT
        );
        assert_eq!(error_status("browser_attached"), StatusCode::CONFLICT);
    }
}
