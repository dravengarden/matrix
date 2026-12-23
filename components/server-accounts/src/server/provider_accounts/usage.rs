//! Named account quota: native subscriptions (a login on one Machine) and
//! portable accounts (a Service vault credential on every Machine, see
//! [`portable`]). The same owner/binding admission serves UI and agents.
use super::*;
use crate::provider_account::ProviderAccountId;
use crate::store::provider_accounts::logins::NativeCompletion;
use crate::usage::native::Scope;

mod eval_snapshots;
mod passive;
mod pools;
pub(crate) mod portable;
pub use portable::renewal::launch_hold;
mod snapshot;
use snapshot::{UsageReadSnapshot, observes_binding};

pub mod reset;

#[derive(Clone)]
struct Target {
    operation: String,
    completion: NativeCompletion,
    provider: String,
    source: String,
    /// The exact installed release verified for this login; a reset is
    /// decided from it, never from a later second lookup.
    installed: crate::machine_protocol::PluginInventory,
}

/// The read model's account target: which credential an observation binds.
enum Resolved {
    Native(Box<Target>),
    Portable(Box<portable::Target>),
}

impl Resolved {
    fn scope(&self) -> Scope {
        match self {
            Self::Native(target) => Scope::from(target.completion.clone()),
            Self::Portable(target) => Scope::Portable(target.scope.clone()),
        }
    }

    fn provider(&self) -> &str {
        match self {
            Self::Native(target) => &target.provider,
            Self::Portable(target) => &target.binding.account,
        }
    }
}

/// Internal: a verified native login exists, but the generation that would
/// query it declares no account usage (an Antigravity Machine before 0.2.10).
/// Public as `account_usage_unsupported`; the read model still reports the
/// sign-in (`signed_in`).
const SIGNED_IN_USAGE_UNSUPPORTED: &str = "account_usage_unsupported_signed_in";

fn public_code(code: &'static str) -> &'static str {
    if code == SIGNED_IN_USAGE_UNSUPPORTED {
        "account_usage_unsupported"
    } else {
        code
    }
}

/// What a native login is resolved for: any usage-capable login, or only
/// a login whose Machine can spend a banked reset under host policy.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Purpose {
    Usage,
    Reset,
}

async fn target(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<Resolved, &'static str> {
    let mut snapshot = UsageReadSnapshot::default();
    target_with(state, owner, id, &mut snapshot).await
}

async fn target_with(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
    snapshot: &mut UsageReadSnapshot,
) -> Result<Resolved, &'static str> {
    // One binding serves the read and its reset support: a login that can
    // also spend a reset wins over a read-only one on another Machine.
    match target_for(state, owner, id, Purpose::Reset, snapshot).await {
        Ok(resolved) => Ok(resolved),
        Err(code) => {
            if let Some(account) = snapshot
                .registry
                .as_ref()
                .and_then(|registry| registry.accounts.iter().find(|account| &account.id == id))
                && (!account.available() || super::portable::provider(state, &account.provider_id))
            {
                return Err(code);
            }
            target_for(state, owner, id, Purpose::Usage, snapshot).await
        }
    }
}

async fn target_for(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
    purpose: Purpose,
    snapshot: &mut UsageReadSnapshot,
) -> Result<Resolved, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let (revision, account) = {
        let registry = snapshot.registry(store, owner).await?;
        let account = registry
            .accounts
            .iter()
            .find(|account| &account.id == id)
            .cloned()
            .ok_or("account_unavailable")?;
        (registry.revision, account)
    };
    if !account.available() {
        return Err("account_disabled");
    }
    if passive::supported(&account.provider_id) {
        return Err("account_usage_unsupported");
    }
    // A vault account's sessions run from its Service replica on any
    // Machine, whatever native login it may also have.
    if super::portable::provider(state, &account.provider_id) {
        super::named_only_admitted(state, &account.provider_id, id).await?;
        let sign_in = store
            .latest_vault_sign_in(owner, id)
            .await
            .map_err(|_| "unavailable")?;
        let portable =
            portable::target(state, &account, sign_in).unwrap_or(Err("account_usage_unsupported"));
        return portable.map(|target| Resolved::Portable(Box::new(target)));
    }
    if !state
        .provider_catalog
        .native_account_providers()
        .contains(&account.provider_id)
    {
        return Err("account_usage_unsupported");
    }
    let machines: Vec<_> = {
        let all = snapshot.machines(store).await?;
        ranked_native_machines(state, &account, purpose, all)
            .into_iter()
            .cloned()
            .collect()
    };
    let (mut outdated, mut pending, mut unsupported, mut read_only) = (false, false, false, false);
    let mut capability_missing = false;
    for machine in &machines {
        let (login, login_pending) = snapshot.native_login(store, owner, id, &machine.id).await?;
        let Some((operation, completion)) = login else {
            pending |= login_pending;
            continue;
        };
        let Ok(installed) = active_machine_plugin(
            std::slice::from_ref(machine),
            &machine.id,
            &account.provider_id,
        ) else {
            continue;
        };
        if !observes_binding(
            store,
            snapshot,
            owner,
            &operation,
            &completion,
            &account,
            revision,
        )
        .await?
        {
            continue;
        }
        let provider = match usage_provider(state, &installed, &completion.profile) {
            Ok(provider) => provider,
            // A Provider upgrade invalidates a native Claude login by design;
            // say so instead of implying the account never signed in.
            Err(UsageGeneration::Outdated) => {
                outdated = true;
                continue;
            }
            Err(UsageGeneration::Unavailable) => continue,
            // Another login may still declare usage: keep looking.
            Err(UsageGeneration::Unsupported) => {
                unsupported = true;
                continue;
            }
        };
        let Some(binding) = state
            .usage
            .plugin_bindings()
            .into_iter()
            .find(|binding| binding.account == provider)
        else {
            unsupported = true;
            continue;
        };
        // A reset considers only a login whose exact installed release
        // declares resets for this account, before any later login.
        if purpose == Purpose::Reset
            && reset::exact_reset_binding(state, &installed, &provider).is_none()
        {
            read_only = true;
            continue;
        }
        match native_route_after_binding(
            purpose,
            state
                .machine_control
                .check_account_admission(&machine.id, &account.provider_id, id),
            || resets_on(state, &account.provider_id, &machine.id),
        ) {
            Ok(()) => {}
            Err("broker_capability_missing") => {
                capability_missing = true;
                continue;
            }
            Err(_) => {
                read_only = true;
                continue;
            }
        }
        return Ok(Resolved::Native(Box::new(Target {
            operation,
            completion,
            provider,
            source: binding.product_label().into(),
            installed,
        })));
    }
    Err(if capability_missing {
        "broker_capability_missing"
    } else if purpose == Purpose::Reset && read_only {
        // Verified logins exist, but none can spend a reset.
        "account_reset_unsupported"
    } else if pending {
        "native_login_pending"
    } else if outdated {
        "native_login_outdated"
    } else if unsupported {
        SIGNED_IN_USAGE_UNSUPPORTED
    } else {
        "native_login_required"
    })
}

/// The ranking is only a snapshot. The login/profile awaits can span a
/// reconnect or a policy change: a reset must still be supported now.
fn native_route_after_binding(
    purpose: Purpose,
    admission: Result<(), &'static str>,
    resets_on: impl FnOnce() -> bool,
) -> Result<(), &'static str> {
    admission?;
    if purpose == Purpose::Reset && !resets_on() {
        return Err("account_reset_unsupported");
    }
    Ok(())
}

fn ranked_native_machines<'a>(
    state: &AppState,
    account: &crate::store::provider_accounts::Account,
    purpose: Purpose,
    machines: &'a [crate::store::MachineRecord],
) -> Vec<&'a crate::store::MachineRecord> {
    let mut machines: Vec<_> = machines
        .iter()
        .filter(|machine| !machine.revoked)
        // A reset considers only logins whose Machine can spend one under
        // host policy, before ranking: an old or disallowed login never
        // masks an eligible one.
        .filter(|machine| {
            purpose == Purpose::Usage
                || resets_on(state, &account.provider_id, &machine.id)
                || state
                    .machine_control
                    .check_account_admission(&machine.id, &account.provider_id, &account.id)
                    .is_err()
        })
        .collect();
    // Prefer the login whose Machine can serve every named-usage operation
    // (reads and resets) under host policy, so an old or disallowed login
    // never masks an eligible one; the order is deterministic.
    machines.sort_by_key(|machine| {
        (
            machine_rank(state, &account.provider_id, &machine.id),
            machine.id.clone(),
        )
    });
    machines
}

/// Whether a login's Machine can spend a named reset under host policy.
fn resets_on(state: &AppState, provider_id: &str, machine_id: &str) -> bool {
    reset_protocol_current(&state.machine_control, machine_id)
        && state
            .supervisor
            .vendor_request_allowed(provider_id, machine_id)
}

fn reset_protocol_current(
    control: &crate::machine_control::MachineControl,
    machine_id: &str,
) -> bool {
    control
        .connection_protocol(machine_id)
        .is_some_and(|(_, version)| {
            // A two-start reset needs a Machine that enforces its spacing.
            version >= crate::machine_protocol::NATIVE_RESET_SPACING_PROTOCOL_VERSION
        })
}

fn machine_rank(state: &AppState, provider_id: &str, machine_id: &str) -> (bool, u8) {
    login_rank(
        state
            .machine_control
            .connection_protocol(machine_id)
            .map(|(_, version)| version),
        state
            .supervisor
            .vendor_request_allowed(provider_id, machine_id),
    )
}

/// Placement rank of a native login's Machine: allowed by host policy and
/// reset-capable first, then usage-capable, then connected, then offline.
fn login_rank(protocol: Option<u16>, allowed: bool) -> (bool, u8) {
    use crate::machine_protocol::{
        NATIVE_RESET_SPACING_PROTOCOL_VERSION, NATIVE_USAGE_PROTOCOL_VERSION,
    };
    let capability = match protocol {
        Some(version) if version >= NATIVE_RESET_SPACING_PROTOCOL_VERSION => 0,
        Some(version) if version >= NATIVE_USAGE_PROTOCOL_VERSION => 1,
        Some(_) => 2,
        None => 3,
    };
    (!allowed || protocol.is_none(), capability)
}

/// Why a Machine's installed generation cannot serve an account's usage.
#[derive(Debug, PartialEq, Eq)]
enum UsageGeneration {
    /// The native login predates an incompatible Provider update.
    Outdated,
    /// This Machine's installation cannot run the query now.
    Unavailable,
    /// The generation that would run it declares no account usage.
    Unsupported,
}

/// The account-usage provider of the generation a usage query runs on.
///
/// A native Claude login binds its exact signed release: the query runs only
/// where that login still resolves, and that release's declaration decides.
/// An account-sandbox Provider (Antigravity) keeps its credential in the
/// daemon's account home, independent of the Provider release: the query
/// runs on the Machine's active trusted generation, whose declaration
/// decides, and the daemon admits only the login's current signed-in
/// credential generation of an unfenced account.
fn usage_provider(
    state: &AppState,
    installed: &crate::machine_protocol::PluginInventory,
    profile: &crate::provider_account::NativeProfileReceipt,
) -> Result<String, UsageGeneration> {
    let package = state.provider_catalog.package(
        &installed.plugin_id,
        &installed.plugin_version,
        &installed.generation_digest,
    );
    let resolve = |authentication| {
        resolve_provider_generation_with_auth(
            &state.provider_catalog,
            &state.plugin_catalog,
            std::slice::from_ref(installed),
            &profile.provider_id,
            authentication,
        )
        .map(drop)
    };
    choose_usage_provider(
        package.as_ref(),
        installed,
        profile,
        || resolve(SchedulingAuthentication::Native(profile)),
        || resolve(SchedulingAuthentication::Discovery),
        || {
            state.provider_catalog.account_usage_provider(
                &profile.provider_id,
                &profile.provider_version,
                &profile.generation_digest,
            )
        },
    )
}

/// [`usage_provider`]'s decision, given the installed generation's trusted
/// package and the resolutions it may need.
fn choose_usage_provider(
    installed_package: Option<&cowboy_provider_sdk::ProviderPackage>,
    installed: &crate::machine_protocol::PluginInventory,
    profile: &crate::provider_account::NativeProfileReceipt,
    resolve_login: impl FnOnce() -> Result<(), String>,
    resolve_installed: impl FnOnce() -> Result<(), String>,
    signed_in_usage: impl FnOnce() -> Option<String>,
) -> Result<String, UsageGeneration> {
    let use_active_release = installed_package.is_some_and(|package| {
        package.manifest.runtime.isolation
            == Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1)
            || crate::provider_account::named_only(&package.manifest.id)
    });
    if !use_active_release {
        resolve_login().map_err(|error| {
            if error == "native_provider_generation_mismatch" {
                UsageGeneration::Outdated
            } else {
                UsageGeneration::Unavailable
            }
        })?;
        return signed_in_usage().ok_or(UsageGeneration::Unsupported);
    }
    if profile.account_id.is_default()
        || profile.generation == 0
        || profile.provider_id != installed.plugin_id
    {
        return Err(UsageGeneration::Unavailable);
    }
    resolve_installed().map_err(|_| UsageGeneration::Unavailable)?;
    installed_package
        .and_then(|package| package.manifest.host.account_usage.as_ref())
        .map(|usage| usage.provider.clone())
        .ok_or(UsageGeneration::Unsupported)
}

fn error_message(code: &str) -> &str {
    match code {
        "account_disabled" => "This account is disabled.",
        "account_usage_unsupported" => "This Provider does not support background account usage.",
        "native_login_required" => "Sign in on a Machine to query this account's usage.",
        "native_login_pending" => {
            "A newer sign-in has not finished. Finish or cancel it in Settings → Subscriptions."
        }
        "native_login_outdated" => {
            "The Provider was updated after this account signed in. Sign in again to use it and query its usage."
        }
        "machine_usage_update_required" => {
            "The Machine that would query this account's usage needs an update."
        }
        "machine_unavailable" => {
            "The signed-in Machine is offline. Usage will refresh when it reconnects."
        }
        "native_usage_authentication_required" => {
            "This Machine's native login needs renewal. Sign in again to refresh usage."
        }
        "antigravity_account_not_admitted" => {
            "The Service has not admitted this Antigravity account."
        }
        "antigravity_account_blocked" | "account_blocked" => {
            "The account is blocked; unblock it before querying usage."
        }
        "account_busy" | "native_usage_busy" | "machine_usage_busy" => {
            "This Machine is busy. Matrix will retry the usage query automatically."
        }
        "broker_capability_missing" => {
            "The Machine no longer advertises this account's required serialized admission."
        }
        "containment_unavailable" | "account_exit_unconfirmed" => {
            "The Machine could not confirm exclusive process ownership for this account."
        }
        "runtime_not_allowed" => {
            "This Provider cannot currently run on the Machine that would query its usage."
        }
        "native_usage_collector_unavailable" | "native_usage_home_unsupported" => {
            "The installed Provider cannot query this native login. Check its Machine installation."
        }
        "native_usage_profile_changed" | "account_binding_changed" => {
            "This account's login changed. Matrix will query the current login."
        }
        "native_usage_collector_failed" => {
            "The native quota query failed. Matrix will retry automatically."
        }
        "portable_credentials_required" => {
            "Sign in or enter this account's API key in Settings → Subscriptions to query its usage."
        }
        "portable_usage_machine_unavailable" => {
            "No connected Machine can query this account's usage. Usage will refresh when one reconnects."
        }
        "portable_usage_replica_pending" => {
            "The Machine has not received this account's current credentials yet. Matrix will retry automatically."
        }
        "portable_usage_authentication_required" => {
            "This account's sign-in needs renewal. Sign in again in Settings → Subscriptions to refresh usage."
        }
        "portable_usage_busy" => {
            "This account's credentials are being updated. Matrix will retry the usage query automatically."
        }
        "native_usage_throttled" | "portable_usage_throttled" => {
            "The Provider asked Matrix to slow down. Usage will refresh later."
        }
        "portable_usage_refresh_unsupported" => {
            "This Provider's installed usage collector could renew the account's sign-in, so it is not run for this account. A Provider update that never renews during usage queries enables it."
        }
        "portable_usage_collector_unavailable" | "portable_usage_account_required" => {
            "The installed Provider cannot query this account's usage. Check its Machine installation."
        }
        "portable_usage_collector_failed" | "portable_usage_temporarily_unavailable" => {
            "The account quota query failed. Matrix will retry automatically."
        }
        "native_usage_location_unsupported" => {
            "Google does not report quota for this account's location. Sessions may still work; Matrix checks again rarely."
        }
        "usage_admission_unavailable" => {
            "Usage collection is paused. The Service admission ledger needs repair and a restart."
        }
        "account_reset_unsupported" | "native_reset_unsupported" => {
            "This account's Provider does not offer usage resets."
        }
        "usage_reset_paced" => {
            "Usage requests to this Provider are paced; no reset was sent. Matrix now holds the Provider for this reset; send it again when the wait ends."
        }
        "native_reset_outcome_unknown" | "reset_outcome_unknown" => {
            "The reset outcome is unknown. Check credits before trying again."
        }
        "native_reset_expired" => "The reset was not started in time; no reset was sent.",
        "reset_confirmation_required" => "Type confirm to use a reset.",
        "reset_schedule_time_invalid" => {
            "Choose a time at least one minute ahead and within a year."
        }
        "reset_credit_invalid" => {
            "The confirmed reset is invalid. Refresh usage and confirm again."
        }
        "portable_reset_identity_required" => {
            "Sign in to this account again before using its resets: Matrix has not verified which subscription it is."
        }
        "reset_authentication_required" => {
            "This account's sign-in needs renewal before a reset can be used."
        }
        "reset_credit_changed" => "The available reset changed. Refresh usage and confirm again.",
        "reset_unavailable" => "No reset is currently usable for this account.",
        "reset_refused" => "The Provider refused this reset; no reset was sent.",
        _ => "Account usage could not be refreshed. Matrix will retry automatically.",
    }
}

pub async fn read_one(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<Value, &'static str> {
    let mut snapshot = UsageReadSnapshot::default();
    read_one_with(state, owner, id, &mut snapshot).await
}

async fn read_one_with(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
    snapshot: &mut UsageReadSnapshot,
) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let (provider_id, available) = snapshot
        .registry(store, owner)
        .await?
        .accounts
        .iter()
        .find(|account| &account.id == id)
        .map(|account| (account.provider_id.clone(), account.available()))
        .ok_or("account_unavailable")?;
    let mut value = json!({"account_id":id,"provider_id":provider_id,"refreshing":false});
    if available && passive::supported(&provider_id) {
        passive::attach(&mut value, store, owner, &provider_id, id).await;
        return Ok(value);
    }
    // The owner's pending schedule, also while a reset is unavailable: it
    // can still be cancelled, and the timer withdraws it if it cannot run.
    if let Ok(Some(schedule)) = store.account_reset_schedule(owner, id.as_str()).await {
        value["reset_schedule"] = json!({"fire_at_ms":schedule.fire_at_ms});
    }
    let target = match target_with(state, owner, id, snapshot).await {
        Ok(target) => target,
        Err(code) => {
            if code == SIGNED_IN_USAGE_UNSUPPORTED {
                value["signed_in"] = json!(true);
            }
            let code = public_code(code);
            value["reason"] = json!(code);
            value["message"] = json!(error_message(code));
            return Ok(value);
        }
    };
    // One placement decides both the reported Machine and reset support.
    let (machine_id, resets_supported) = match &target {
        Resolved::Native(native) => (
            Some(native.completion.machine_id.clone()),
            reset::supported_for(state, &target),
        ),
        Resolved::Portable(portable) => match portable::placement(state, owner, id, portable) {
            Ok(placed) => (
                Some(placed.0.clone()),
                reset::supported_placed(state, (**portable).clone(), placed),
            ),
            Err(code) => (None, Err(code)),
        },
    };
    // A cached placement refusal describes the Machines as they were; once a
    // collection could be placed again it is no longer the reason.
    let placed_now = matches!(target, Resolved::Portable(_)) && machine_id.is_some();
    value["machine_id"] = json!(machine_id);
    value["available"] = json!(true);
    value["signed_in"] = json!(true);
    let cache = state.usage.native.entry(owner, id.as_str());
    value["refreshing"] = json!(cache.collection.try_lock().is_err());
    // A read neither takes the database admission write lock nor binds a cache
    // generation. Delayed reads cannot erase a newer login's observation.
    let entry = cache.data.lock().snapshot(&target.scope());
    let budget = state.usage.limiter.view(
        target.provider(),
        &crate::usage::limiter::Limiter::account_key(owner, id.as_str()),
        now_ms(),
    );
    let retry_at_ms = budget.retry_at_ms(now_ms());
    let stopped = budget.next_allowed_ms == i64::MAX;
    // Whether a reset of exactly this resolved binding can be spent now,
    // and otherwise why not (the Web explains it only where credits exist).
    // A failed-closed admission ledger refuses every reset, so none is offered.
    let resets_supported = if stopped {
        resets_supported.and(Err("usage_admission_unavailable"))
    } else {
        resets_supported
    };
    value["resets_supported"] = json!(resets_supported.is_ok());
    if let Err(code) = resets_supported {
        let code = public_code(code);
        value["reset_unavailable_reason"] = json!(code);
        value["reset_unavailable_message"] = json!(error_message(code));
    }
    let durable_renewal = match &target {
        Resolved::Native(native) => store
            .native_login_renewal(owner, id, &native.completion.machine_id)
            .await
            .ok()
            .flatten()
            .filter(|renewal| {
                renewal.generation == native.completion.profile.generation
                    && renewal.request_id == native.completion.profile.request_id
            }),
        Resolved::Portable(_) => None,
    };
    value["usage"] = json!(entry.usage);
    if value["usage"].is_object() {
        value["usage"]["refresh"] = json!({
            "last_attempt_at_ms":entry.last_attempt_at_ms,
            "manual_refresh_after_ms":retry_at_ms,
            "next_auto_refresh_at_ms":retry_at_ms,
            "stale":stopped || entry.error.is_some() || durable_renewal.is_some(),
        });
    }
    value["last_attempt_at_ms"] = json!(budget.last_attempt_ms);
    value["next_refresh_at_ms"] = json!(retry_at_ms);
    if let Some(code) = if stopped {
        Some("usage_admission_unavailable")
    } else {
        current_error(entry.error, placed_now).or_else(|| {
            durable_renewal
                .as_ref()
                .map(|_| "native_usage_authentication_required")
        })
    } {
        value["reason"] = json!(code);
        value["message"] = json!(error_message(code));
    }
    Ok(value)
}

/// The cached error to report, without a placement refusal that a currently
/// possible placement has superseded.
fn current_error(error: Option<&'static str>, placed_now: bool) -> Option<&'static str> {
    error.filter(|code| !(placed_now && portable::placement_refusal(code)))
}

pub async fn list_value(state: &AppState, owner: &str) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(|_| "unavailable")?;
    let mut accounts = Vec::with_capacity(registry.accounts.len());
    state.usage.native.retain(
        owner,
        &registry
            .accounts
            .iter()
            .map(|account| account.id.as_str())
            .collect::<Vec<_>>(),
    );
    let list_accounts = registry.accounts.clone();
    let mut snapshot = UsageReadSnapshot::with_registry(registry);
    for account in list_accounts {
        accounts.push(
            read_one_with(state, owner, &account.id, &mut snapshot)
                .await
                .unwrap_or_else(|code| {
                    json!({"account_id":account.id,"provider_id":account.provider_id,
                "reason":code,"message":error_message(code),"refreshing":false})
                }),
        );
    }
    for row in &mut accounts {
        if let (Some(id), Some(at)) = (
            row["account_id"].as_str(),
            row["usage"]["observed_at_ms"].as_i64(),
        ) && let Ok(pools) = store.verified_pools(owner, id, at).await
            && !pools.is_empty()
        {
            row["verified_pools"] = json!(pools);
        }
    }
    Ok(json!({"accounts":accounts}))
}

/// Owners whose named accounts are being refreshed by a global refresh.
static OWNER_REFRESHES: std::sync::LazyLock<parking_lot::Mutex<std::collections::HashSet<String>>> =
    std::sync::LazyLock::new(Default::default);

/// Refresh every available named account of `owner` once, serially, as part
/// of a global usage refresh. A global refresh arriving while one is running
/// joins it instead of starting another, and each account keeps its own
/// budget, so an account that is not due sends nothing. Results publish
/// through the shared cache and its change broadcast.
pub fn refresh_owner_accounts(state: &Arc<AppState>, owner: &str) {
    struct Running(String);
    impl Drop for Running {
        fn drop(&mut self) {
            OWNER_REFRESHES.lock().remove(&self.0);
        }
    }
    if !OWNER_REFRESHES.lock().insert(owner.to_owned()) {
        return;
    }
    let running = Running(owner.to_owned());
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let owner = running.0.clone();
        let Some(store) = state.store.as_ref() else {
            return;
        };
        let Ok(registry) = store.provider_accounts(&owner).await else {
            return;
        };
        for account in registry
            .accounts
            .iter()
            .filter(|account| account.available() && !passive::supported(&account.provider_id))
        {
            let _ = refresh_one(&state, &owner, &account.id).await;
        }
        drop(running);
    });
}

pub async fn refresh_one(
    state: &Arc<AppState>,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<(), &'static str> {
    let state = Arc::clone(state);
    let owner = owner.to_owned();
    let id = id.clone();
    // Own the entire admission transaction, not just the later network query.
    // An HTTP/MCP observer may detach while the transaction is committing.
    tokio::spawn(async move { refresh_owned(&state, &owner, &id).await })
        .await
        .map_err(|_| "native_usage_unavailable")?
}

async fn refresh_owned(
    state: &Arc<AppState>,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<(), &'static str> {
    // Resolve ownership before allocating a cache slot for an untrusted ID.
    target(state, owner, id).await.map_err(public_code)?;
    let cache = state.usage.native.entry(owner, id.as_str());
    let collection = Arc::clone(&cache.collection).lock_owned().await;
    let target = match target(state, owner, id).await.map_err(public_code)? {
        Resolved::Native(target) => *target,
        Resolved::Portable(target) => {
            return portable::refresh(state, owner, id, &target, &cache, collection).await;
        }
    };
    let scope = Scope::from(target.completion.clone());
    let key = crate::usage::limiter::Limiter::account_key(owner, id.as_str());
    let mut permit = None;
    let due = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .with_native_login_binding(owner, &target.operation, &target.completion, || {
            let mut entry = cache.data.lock();
            entry.bind(&scope);
            let due = entry.due(now_ms())
                && match state.usage.limiter.start_bounded(
                    &target.provider,
                    &key,
                    now_ms(),
                    now_ms().saturating_add(crate::usage::limiter::REMOTE_POLL_START_BOUND_MS),
                ) {
                    Ok(value) => {
                        permit = Some(value);
                        true
                    }
                    Err(_) => false,
                };
            if due {
                entry.last_attempt_at_ms = now_ms();
            }
            Ok(due)
        })
        .await;
    let due = match due {
        Ok(due) => due,
        Err(_) => {
            if let Some(permit) = permit {
                permit.finish(crate::usage::limiter::Outcome::LocalFailure, now_ms());
            }
            return Err("account_binding_changed");
        }
    };
    if !due {
        return Ok(());
    }
    let attempt_started_at_ms = now_ms();
    state.hub.broadcast_account_usage_changed(owner);
    let mut result = collect(state, owner, &target).await;
    pools::record(state, owner, id, &mut result).await;
    let outcome = collection_outcome(result.as_ref().err().copied());
    let succeeded = result.is_ok();
    let mut outcome = outcome;
    if let Some(store) = state.store.as_ref() {
        let profile = &target.completion.profile;
        match &result {
            Ok(_) => {
                if let Err(error) = store
                    .clear_native_login_renewal(
                        owner,
                        id,
                        &target.completion.machine_id,
                        profile.generation,
                        attempt_started_at_ms,
                    )
                    .await
                {
                    tracing::warn!(%error, account_id = id.as_str(), "clearing native login renewal failed");
                }
            }
            Err("native_usage_authentication_required") => {
                match store
                    .record_native_login_renewal(
                        owner,
                        id,
                        &target.completion.machine_id,
                        profile.generation,
                        &profile.request_id,
                        "native_usage_authentication_required",
                        attempt_started_at_ms,
                    )
                    .await
                {
                    Ok(true) => {
                        let key = crate::usage::limiter::Limiter::account_key(owner, id.as_str());
                        state.usage.limiter.note_native_auth_failure_scope(
                            &key,
                            &target.completion.machine_id,
                            profile.generation,
                        );
                    }
                    Ok(false) => {
                        let superseded = store
                            .native_login_for_session(owner, id, &target.completion.machine_id)
                            .await
                            .ok()
                            .flatten()
                            .is_some_and(|(_, current)| {
                                current.profile.generation > profile.generation
                            });
                        if superseded {
                            // Stale in-flight refresh on a superseded generation
                            // must not reinstall auth backoff after renewal (M5).
                            outcome = crate::usage::limiter::Outcome::Unused;
                        } else {
                            let key =
                                crate::usage::limiter::Limiter::account_key(owner, id.as_str());
                            state.usage.limiter.note_native_auth_failure_scope(
                                &key,
                                &target.completion.machine_id,
                                profile.generation,
                            );
                        }
                    }
                    Err(error) => {
                        tracing::warn!(%error, account_id = id.as_str(), "recording native login renewal failed");
                    }
                }
            }
            Err(_) => {}
        }
    }
    eval_snapshots::spawn(state.store.as_ref(), id.as_str(), &result);
    cache.data.lock().finish(&scope, result);
    if succeeded {
        state.usage.native.persist();
    }
    if let Some(permit) = permit {
        permit.finish(outcome, now_ms());
    }
    drop(collection);
    state.hub.broadcast_account_usage_changed(owner);
    tracing::debug!(
        account_id = id.as_str(),
        "native account usage refresh settled"
    );
    Ok(())
}

/// Persist an advisory renewal observation triggered by a live worker or
/// pre-launch broker authentication failure on a named native-only account,
/// then notify connected clients to refresh their login & usage metadata.
pub fn handle_native_auth_expired(
    state: &Arc<AppState>,
    notification: cowboy::controller_hooks::NativeAuthExpiredNotification,
) {
    let state = Arc::clone(state);
    tokio::spawn(async move {
        let Some(store) = state.store.as_ref() else {
            return;
        };
        let Ok(Some((_, completion))) = store
            .native_login_for_generation(
                &notification.owner_user_id,
                &notification.account_id,
                &notification.machine_id,
                notification.generation,
            )
            .await
        else {
            return;
        };
        let profile = &completion.profile;
        match store
            .record_native_login_renewal(
                &notification.owner_user_id,
                &notification.account_id,
                &notification.machine_id,
                profile.generation,
                &profile.request_id,
                "native_usage_authentication_required",
                notification.observed_at_ms,
            )
            .await
        {
            Ok(true) => {
                tracing::warn!(
                    account_id = notification.account_id.as_str(),
                    machine_id = notification.machine_id.as_str(),
                    generation = profile.generation,
                    "recorded advisory native login renewal from runtime authentication failure"
                );
                state
                    .hub
                    .broadcast_account_usage_changed(&notification.owner_user_id);
            }
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(
                    %error,
                    account_id = notification.account_id.as_str(),
                    machine_id = notification.machine_id.as_str(),
                    generation = profile.generation,
                    "recording native login renewal from runtime authentication failure failed"
                );
            }
        }
    });
}

fn collection_outcome(error: Option<&str>) -> crate::usage::limiter::Outcome {
    use crate::usage::limiter::Outcome;
    match error {
        None => Outcome::Success,
        Some("native_usage_authentication_required" | "portable_usage_authentication_required") => {
            Outcome::Authentication
        }
        Some("portable_usage_throttled" | "native_usage_throttled") => Outcome::Throttled,
        // A vendor refusal for the account: never retry quickly.
        Some("native_usage_location_unsupported") => Outcome::Throttled,
        Some(
            "machine_unavailable"
            | "machine_usage_update_required"
            | "machine_connection_changed"
            | "account_busy"
            | "broker_capability_missing"
            | "containment_unavailable"
            | "account_exit_unconfirmed"
            | "native_usage_busy"
            | "machine_usage_busy"
            | "account_binding_changed"
            | "native_usage_profile_changed"
            | "native_usage_collector_unavailable"
            | "native_usage_home_unsupported"
            | "runtime_not_allowed"
            | "native_usage_dispatch_failed"
            | "portable_usage_machine_unavailable"
            | "portable_usage_replica_pending"
            | "portable_usage_busy"
            | "portable_usage_account_required"
            | "portable_usage_collector_unavailable"
            | "portable_usage_refresh_unsupported"
            | "portable_usage_dispatch_failed"
            | "antigravity_account_not_admitted"
            | "antigravity_account_blocked"
            | "account_blocked",
        ) => Outcome::LocalFailure,
        Some(_) => Outcome::Failure,
    }
}

async fn collect(state: &AppState, owner: &str, target: &Target) -> Result<Value, &'static str> {
    let completion = &target.completion;
    let store = state.store.as_ref().ok_or("unavailable")?;
    let (connection, _) = state
        .machine_control
        .connection_protocol(&completion.machine_id)
        .ok_or("machine_unavailable")?;
    let pending = store
        .with_native_login_binding(owner, &target.operation, completion, || {
            // Keep transport/admission reasons separate from a database binding
            // rejection, without exporting arbitrary internal error text.
            Ok(
                if state
                    .supervisor
                    .vendor_request_allowed(&completion.profile.provider_id, &completion.machine_id)
                {
                    state
                        .machine_control
                        .begin_native_usage(&connection, &completion.profile)
                        .map_err(|code| dispatch_error(&code))
                } else {
                    Err("runtime_not_allowed")
                },
            )
        })
        .await
        .map_err(|_| "account_binding_changed")??;
    let raw = pending
        .await
        .map_err(|code| crate::machine_protocol::native_usage_error_code(&code))?;
    let machines = store.list_machines().await.map_err(|_| "unavailable")?;
    let installed = active_machine_plugin(
        &machines,
        &completion.machine_id,
        &completion.profile.provider_id,
    )
    .map_err(|_| "native_usage_unavailable")?;
    store.with_native_login_binding(owner, &target.operation, completion, || {
        anyhow::ensure!(state.machine_control.is_current(&connection), "machine_connection_changed");
        anyhow::ensure!(state.supervisor.vendor_request_allowed(&completion.profile.provider_id, &completion.machine_id), "runtime_not_allowed");
        anyhow::ensure!(
            usage_provider(state, &installed, &completion.profile).as_deref() == Ok(target.provider.as_str()),
            "native_usage_unavailable"
        );
        anyhow::ensure!(raw["status"] == "available" && raw["rate_limits"].is_object(), "native_usage_unavailable");
        Ok(json!({
            "provider":target.provider,"status":"available","source":target.source,
            "observed_at_ms":now_ms(),"account":raw.get("account"),"rate_limits":raw["rate_limits"],
        }))
    }).await.map_err(|_| "native_usage_unavailable")
}

fn dispatch_error(code: &str) -> &'static str {
    if matches!(
        code,
        "broker_capability_missing" | "account_busy" | "containment_unavailable"
    ) {
        return crate::machine_protocol::native_usage_error_code(code);
    }
    match code {
        "Machine pending request budget exceeded" => "machine_usage_busy",
        "Machine is not connected" | "Machine disconnected" => "machine_unavailable",
        "Machine operation connection is no longer current" => "machine_connection_changed",
        _ => "native_usage_dispatch_failed",
    }
}

pub async fn list(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
) -> Response {
    response(list_value(&state, &auth.principal.user_id).await)
}

pub async fn refresh(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<ProviderAccountId>,
) -> Response {
    match refresh_one(&state, &auth.principal.user_id, &id).await {
        Ok(()) => response(read_one(&state, &auth.principal.user_id, &id).await),
        Err(code) => response(Err(code)),
    }
}

pub async fn read(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<ProviderAccountId>,
) -> Response {
    response(read_one(&state, &auth.principal.user_id, &id).await)
}

fn response(result: Result<Value, &'static str>) -> Response {
    match result {
        Ok(value) => ([(header::CACHE_CONTROL, "no-store")], Json(value)).into_response(),
        Err(code) => (
            StatusCode::BAD_REQUEST,
            Json(json!({"error":{"code":code}})),
        )
            .into_response(),
    }
}

/// Bounded serial collection avoids simultaneously launching one CLI per account.
pub async fn run(state: Arc<AppState>) {
    loop {
        let mut candidates = Vec::new();
        if let Some(store) = &state.store
            && let Ok(users) = store.list_users().await
        {
            for user in users.iter().filter(|user| user.disabled_at_ms.is_none()) {
                if let Ok(registry) = store.provider_accounts(&user.id).await {
                    for account in registry.accounts.iter().filter(|account| {
                        account.available() && !passive::supported(&account.provider_id)
                    }) {
                        candidates.push((user.id.clone(), account.id.clone()));
                    }
                }
            }
        }
        // Oldest first prevents a low Provider budget from always favouring
        // the first accounts in registry order.
        candidates.sort_by_key(|(owner, id)| {
            state
                .usage
                .limiter
                .view(
                    "",
                    &crate::usage::limiter::Limiter::account_key(owner, id.as_str()),
                    now_ms(),
                )
                .last_attempt_ms
        });
        for (owner, id) in candidates {
            let _ = refresh_one(&state, &owner, &id).await;
        }
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
    }
}

#[cfg(test)]
pub(super) mod native_target_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_placement_refusal_is_not_reported_once_placement_succeeds() {
        let refused = Some("portable_usage_refresh_unsupported");
        assert_eq!(current_error(refused, false), refused);
        assert_eq!(current_error(refused, true), None);
        // An observation's outcome stays until the next collection replaces it.
        let observed = Some("portable_usage_authentication_required");
        assert_eq!(current_error(observed, true), observed);
        assert_eq!(current_error(None, true), None);
    }

    fn package(source: &str) -> cowboy_provider_sdk::ProviderPackage {
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(source).unwrap();
        cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
    }

    fn installed(
        package: &cowboy_provider_sdk::ProviderPackage,
    ) -> crate::machine_protocol::PluginInventory {
        serde_json::from_value(json!({
            "plugin_id": package.manifest.id, "plugin_version": package.manifest.version,
            "generation_digest": "sha256:installed", "contract_fingerprint": "contract",
            "state": "active",
        }))
        .unwrap()
    }

    fn profile(
        provider: &str,
        version: &str,
        generation: u64,
    ) -> crate::provider_account::NativeProfileReceipt {
        serde_json::from_value(json!({
            "account_id": "11111111-1111-4111-8111-111111111111",
            "provider_id": provider, "request_id": "login", "generation": generation,
            "method": "google-subscription", "provider_version": version,
            "generation_digest": "sha256:signed-in", "auth_contract_fingerprint": "contract",
            "identity": {"authority": "google", "subject": "owner", "tenant": null},
        }))
        .unwrap()
    }

    fn mismatch() -> Result<(), String> {
        Err("native_provider_generation_mismatch".into())
    }

    #[test]
    fn a_sandboxed_login_reads_quota_on_the_installed_generation_across_upgrades() {
        let antigravity = package(include_str!(
            "../../../../../plugins/antigravity/provider.json"
        ));
        let installed = installed(&antigravity);
        // Signed in on an earlier release that declared no usage: the
        // installed generation's declaration decides, never the login's.
        let old = profile("antigravity", "0.2.5", 1);
        assert_eq!(
            choose_usage_provider(
                Some(&antigravity),
                &installed,
                &old,
                mismatch,
                || Ok(()),
                || None
            ),
            Ok("antigravity".to_owned())
        );
        // The installed generation must still be trusted on this Machine.
        assert_eq!(
            choose_usage_provider(
                Some(&antigravity),
                &installed,
                &old,
                || Ok(()),
                || Err("untrusted".into()),
                || None
            ),
            Err(UsageGeneration::Unavailable)
        );
        for invalid in [
            profile("antigravity", "0.2.5", 0),
            profile("claude-code", "0.2.5", 1),
        ] {
            assert_eq!(
                choose_usage_provider(
                    Some(&antigravity),
                    &installed,
                    &invalid,
                    || Ok(()),
                    || Ok(()),
                    || None
                ),
                Err(UsageGeneration::Unavailable)
            );
        }
        let mut silent = antigravity.clone();
        silent.manifest.host.account_usage = None;
        assert_eq!(
            choose_usage_provider(
                Some(&silent),
                &installed,
                &old,
                || Ok(()),
                || Ok(()),
                || None
            ),
            Err(UsageGeneration::Unsupported)
        );
    }

    #[test]
    fn a_native_claude_login_still_binds_its_signed_release() {
        let claude = package(include_str!(
            "../../../../../plugins/claude-code/provider.json"
        ));
        let installed = installed(&claude);
        let login = profile("claude-code", "3.0.0", 1);
        assert_eq!(
            choose_usage_provider(
                Some(&claude),
                &installed,
                &login,
                mismatch,
                || Ok(()),
                || Some("x".into())
            ),
            Err(UsageGeneration::Outdated)
        );
        assert_eq!(
            choose_usage_provider(
                Some(&claude),
                &installed,
                &login,
                || Err("other".into()),
                || Ok(()),
                || None
            ),
            Err(UsageGeneration::Unavailable)
        );
        assert_eq!(
            choose_usage_provider(
                Some(&claude),
                &installed,
                &login,
                || Ok(()),
                || Ok(()),
                || None
            ),
            Err(UsageGeneration::Unsupported)
        );
        assert_eq!(
            choose_usage_provider(
                Some(&claude),
                &installed,
                &login,
                || Ok(()),
                || Ok(()),
                || Some("anthropic".into())
            ),
            Ok("anthropic".to_owned())
        );
    }

    #[test]
    fn an_old_or_disallowed_login_never_masks_an_eligible_one() {
        use crate::machine_protocol::{
            NATIVE_RESET_PROTOCOL_VERSION, NATIVE_RESET_SPACING_PROTOCOL_VERSION,
            NATIVE_USAGE_PROTOCOL_VERSION,
        };
        let eligible = login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), true);
        for worse in [
            // A Machine that cannot enforce the reset spacing never ranks
            // as reset-capable.
            login_rank(Some(NATIVE_RESET_PROTOCOL_VERSION), true),
            login_rank(Some(NATIVE_USAGE_PROTOCOL_VERSION), true),
            login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), false),
            login_rank(Some(1), true),
            login_rank(None, true),
        ] {
            assert!(eligible < worse, "{worse:?}");
        }
        assert!(
            login_rank(Some(NATIVE_USAGE_PROTOCOL_VERSION), true)
                < login_rank(Some(NATIVE_RESET_SPACING_PROTOCOL_VERSION), false)
        );
    }

    #[test]
    fn account_admission_native_reset_rechecks_protocol_after_reconnect() {
        use crate::machine_protocol::{
            NATIVE_RESET_SPACING_PROTOCOL_VERSION as RESET,
            SERIALIZED_ACCOUNT_ADMISSION_PROTOCOL_VERSION as ADMISSION,
            account_admission::{Capabilities, SerializedAccount},
        };
        let control = crate::machine_control::MachineControl::default();
        let account = ProviderAccountId::default();
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let required = SerializedAccount::new("fixture", &account);
        // A latched but downgraded Machine is retained by the initial
        // ranking so it can report the capability refusal.
        control.install_with_account_admission(
            "machine".into(),
            "before".into(),
            false,
            ADMISSION - 1,
            tx,
            Capabilities::new(vec![required], vec![]),
        );
        assert!(
            control
                .check_account_admission("machine", "fixture", &account)
                .is_err()
        );
        // During the binding awaits the connection is replaced. Even if
        // the requirement no longer blocks this connection, the reset
        // spacing protocol must be checked again.
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        control.install("machine".into(), "after".into(), false, RESET - 1, tx);
        let admission = control.check_account_admission("machine", "fixture", &account);
        assert!(admission.is_ok());
        assert_eq!(
            native_route_after_binding(Purpose::Reset, admission, || reset_protocol_current(
                &control, "machine"
            )),
            Err("account_reset_unsupported")
        );
        assert_eq!(
            native_route_after_binding(Purpose::Usage, admission, || reset_protocol_current(
                &control, "machine"
            )),
            Ok(())
        );
    }

    #[test]
    fn an_outdated_login_explains_the_provider_update() {
        let outdated = error_message("native_login_outdated");
        assert_ne!(outdated, error_message("native_login_required"));
        assert!(outdated.contains("updated") && outdated.contains("Sign in again"));
        let pending = error_message("native_login_pending");
        assert!(pending.contains("Finish or cancel"), "{pending}");
    }

    #[test]
    fn local_native_failures_leave_other_provider_accounts_available() {
        use crate::usage::limiter::{Limiter, Outcome};
        for reason in [
            "machine_unavailable",
            "machine_usage_update_required",
            "machine_connection_changed",
            "native_usage_busy",
            "machine_usage_busy",
            "account_binding_changed",
            "native_usage_profile_changed",
            "native_usage_collector_unavailable",
            "native_usage_home_unsupported",
            "runtime_not_allowed",
            "native_usage_dispatch_failed",
        ] {
            let limiter = Limiter::new(None);
            limiter
                .start("anthropic", "offline", 1000)
                .unwrap_or_else(|_| panic!("start"))
                .finish(collection_outcome(Some(reason)), 1000);
            limiter
                .start("anthropic", "online", 61_000)
                .unwrap_or_else(|_| panic!("{reason}"))
                .finish(Outcome::Success, 61_000);
        }
        assert_eq!(
            collection_outcome(Some("native_usage_collector_failed")),
            Outcome::Failure
        );
        assert_eq!(
            collection_outcome(Some("native_usage_authentication_required")),
            Outcome::Authentication
        );
    }
}
