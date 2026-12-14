//! Standalone browser lifecycle on the unchanged Machine browser runtime:
//! Machine eligibility, open (with the at-most-once start page), instance
//! commands, the state read, Clear data and the deletion fence's revoke.
//! Every Machine-side effect of one browser runs under its key's lifecycle
//! lock, the same lock map account browsers use, so an open and a revoke
//! never interleave.

use super::super::*;
use super::destination;
use crate::machine_control::{BrowserCommandError, ConnectionToken};
use crate::machine_protocol::machine_browser::{
    Command, InstanceRef, Purpose, Reason, State as BrowserState, StateEvent, Viewport,
};
use crate::provider_account::ProviderAccountId;
use crate::server::provider_accounts::browser as machine_browser;
use crate::store::standalone_browsers::{self as records, StandaloneBrowser};
use serde_json::{Value, json};

/// How often pending deletions and Clear data requests are retried.
const RECONCILE_INTERVAL: std::time::Duration = std::time::Duration::from_secs(30);

/// Map a failure to a route code, keeping its cause in the log.
pub fn logged<E: std::fmt::Display>(code: &'static str) -> impl FnOnce(E) -> &'static str {
    move |error| {
        tracing::warn!(%error, code, "standalone browser request failed");
        code
    }
}

pub fn gate_open(state: &AppState) -> bool {
    state
        .service_config
        .get(&crate::config::schema::BROWSERS_STANDALONE)
}

pub fn gate(state: &AppState) -> Result<(), &'static str> {
    if gate_open(state) {
        Ok(())
    } else {
        Err("standalone_browser_disabled")
    }
}

pub fn key_of(owner: &str, browser_id: &str) -> ProviderAccountId {
    records::browser_key(owner, browser_id)
}

/// The owner's browser `browser_id`; another owner's is indistinguishable
/// from none, and so is any id that is not a `brw-` id (an account id, a
/// share id or a browser key).
pub async fn owned(
    state: &AppState,
    owner: &str,
    browser_id: &str,
) -> Result<StandaloneBrowser, &'static str> {
    if !records::browser_id_valid(browser_id) {
        return Err("browser_not_found");
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    store
        .standalone_browser(owner, browser_id)
        .await
        .map_err(logged("unavailable"))?
        .ok_or("browser_not_found")
}

/// A live (not deleting) browser the owner may start or drive.
pub async fn launchable(
    state: &AppState,
    owner: &str,
    browser_id: &str,
) -> Result<StandaloneBrowser, &'static str> {
    gate(state)?;
    let row = owned(state, owner, browser_id).await?;
    if row.deleting() {
        return Err("browser_deleting");
    }
    Ok(row)
}

/// Whether `connection` may host a new standalone browser start: an
/// available browser capability with at least one instance slot.
pub fn eligible_on(state: &AppState, connection: &ConnectionToken) -> bool {
    state.machine_control.is_current(connection)
        && state
            .browsers
            .capability_on(connection)
            .is_some_and(|capability| capability.available && capability.max_instances > 0)
}

/// The current connection of an eligible Machine.
pub fn eligible(state: &AppState, machine_id: &str) -> Result<ConnectionToken, &'static str> {
    let connection = machine_browser::connection_for(state, machine_id).map_err(|refused| {
        tracing::debug!(
            refused,
            machine_id,
            "standalone browser Machine not connected"
        );
        "browser_machine_unavailable"
    })?;
    destination::policy(state, &connection)?;
    if eligible_on(state, &connection) {
        Ok(connection)
    } else {
        Err("browser_machine_unavailable")
    }
}

/// Machines a new standalone browser may be created on.
pub fn capable_machines(state: &AppState) -> Vec<String> {
    state
        .browsers
        .available_machines()
        .into_iter()
        .filter(|machine| eligible(state, machine).is_ok())
        .collect()
}

/// Refuse a derived key that equals any Provider account, share or legacy
/// card key of the owner (the domains differ; this is defense in depth).
pub async fn key_conflict(
    state: &AppState,
    owner: &str,
    key: &ProviderAccountId,
) -> Result<(), &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(logged("unavailable"))?;
    let shares = store
        .browser_shares(owner)
        .await
        .map_err(logged("unavailable"))?;
    let conflict = registry.accounts.iter().any(|account| &account.id == key)
        || shares.shares.iter().any(|share| &share.browser_key == key)
        || crate::store::provider_accounts::legacy_cards::CARDS
            .iter()
            .any(|card| {
                &crate::store::provider_accounts::legacy_cards::browser_key(owner, card) == key
            });
    if conflict {
        Err("browser_key_conflict")
    } else {
        Ok(())
    }
}

/// A URL the Machine (`validate_url`: bounded `https://`) and the launcher
/// (printable ASCII without quotes or backslashes) both accept, with a
/// non-empty host.
pub fn start_url_valid(url: &str) -> bool {
    crate::machine_protocol::machine_browser::validate_url(url).is_ok()
        && url.bytes().all(|byte| {
            (0x21..0x7f).contains(&byte) && byte != b'"' && byte != b'\'' && byte != b'\\'
        })
        && url["https://".len()..]
            .split(['/', '?', '#'])
            .next()
            .is_some_and(|host| !host.is_empty() && !host.starts_with(':') && !host.contains('@'))
}

/// The instance as clients see it: named by the browser id, never the key.
pub fn instance_value(browser_id: &str, instance: &InstanceRef) -> Value {
    json!({
        "browser_id": browser_id,
        "instance_id": instance.instance_id,
        "incarnation": instance.incarnation,
    })
}

/// A state event as clients see it (`StandaloneStateEvent`).
pub fn present(browser_id: &str, event: &StateEvent) -> Value {
    let mut value = json!(event);
    value["instance"] = instance_value(browser_id, &event.instance);
    value
}

/// The instance a client names, on the browser key. The echoed browser id
/// must be the route's.
#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct StandaloneInstanceRef {
    pub browser_id: String,
    pub instance_id: String,
    pub incarnation: u64,
}

impl StandaloneInstanceRef {
    pub fn inbound(&self, owner: &str, browser_id: &str) -> Result<InstanceRef, &'static str> {
        if self.browser_id != browser_id || self.instance_id.is_empty() {
            return Err("browser_instance_mismatch");
        }
        Ok(InstanceRef {
            account_id: key_of(owner, browser_id),
            instance_id: self.instance_id.clone(),
            incarnation: self.incarnation,
        })
    }
}

/// Open the browser on its Machine; the first successful open also
/// navigates to the start page, at most once.
pub async fn open(
    state: &AppState,
    owner: &str,
    browser_id: &str,
    viewport: Viewport,
) -> Result<Value, &'static str> {
    viewport.validate().map_err(logged("invalid_viewport"))?;
    let key = key_of(owner, browser_id);
    let _lifecycle = state
        .browsers
        .lifecycle_lock(key.as_str())
        .lock_owned()
        .await;
    let row = launchable(state, owner, browser_id).await?;
    key_conflict(state, owner, &key).await?;
    let connection = eligible(state, &row.machine_id)?;
    let event = state
        .machine_control
        .browser_command(
            &connection,
            machine_browser::request_id("browser-open"),
            Command::Open {
                policy_variant: destination::before_open(state, &connection, &key)?,
                account_id: key.clone(),
                instance_id: row.instance_id.clone(),
                purpose: Purpose::Tab,
                viewport,
                network: destination::launch_network(state, &connection)?,
            },
            machine_browser::OPEN_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, "standalone browser open failed");
            "browser_open_failed"
        })?;
    let store = state.store.as_ref().ok_or("unavailable")?;
    if let Some(revision) = event.profile_revision
        && let Err(error) = store
            .record_standalone_profile_revision(owner, browser_id, revision)
            .await
    {
        tracing::warn!(%error, "standalone browser profile revision not recorded");
    }
    // A deletion or a closed gate that raced the open: stop what it started.
    let still = match owned(state, owner, browser_id).await {
        Ok(now) if now.deleting() => Err("browser_deleting"),
        Ok(_) => gate(state).and_then(|()| destination::reported(state, &connection, &event)),
        Err(code) => Err(code),
    };
    let running = matches!(event.state, BrowserState::Detached | BrowserState::Attached);
    if let Err(code) = still {
        if running || event.state == BrowserState::Starting {
            hibernate_on(state, &row.machine_id, &connection, &event.instance, code).await;
        }
        return Err(code);
    }
    let start_page = if running {
        start_page(state, owner, &row, &connection, &event.instance).await
    } else {
        None
    };
    let mut value = json!({
        "machine_id": row.machine_id,
        "state": present(browser_id, &event),
    });
    if let Some(outcome) = start_page {
        value["start_page"] = json!(outcome);
    }
    Ok(value)
}

/// Navigate to the start page behind its durable claim: never repeated,
/// even when the outcome is unknown.
async fn start_page(
    state: &AppState,
    owner: &str,
    row: &StandaloneBrowser,
    connection: &ConnectionToken,
    instance: &InstanceRef,
) -> Option<&'static str> {
    let url = row.start_url.clone()?;
    if row.start_navigation_ms.is_some() {
        return None;
    }
    let store = state.store.as_ref()?;
    match store
        .claim_standalone_start_navigation(owner, &row.browser_id, now_ms())
        .await
    {
        Ok(true) => {}
        Ok(false) => return None,
        Err(error) => {
            tracing::warn!(%error, "standalone start page not claimed; not navigating");
            return Some("failed");
        }
    }
    if destination::running(state, connection, &instance.account_id).is_err() {
        return Some("failed");
    }
    let request = machine_browser::request_id("browser-start-page");
    let command = Command::Navigate {
        instance: instance.clone(),
        url,
        attachment_id: None,
    };
    let Ok((rx, _pending)) = state
        .machine_control
        .begin_browser_command(connection, &request, command)
    else {
        return Some("failed");
    };
    Some(
        match crate::machine_control::MachineControl::await_browser_command(
            rx,
            machine_browser::COMMAND_TIMEOUT,
        )
        .await
        {
            Ok(_) => "navigated",
            Err(BrowserCommandError::Definite(_)) => "failed",
            Err(BrowserCommandError::Uncertain(_)) => "uncertain",
        },
    )
}

async fn hibernate_on(
    state: &AppState,
    machine_id: &str,
    connection: &ConnectionToken,
    instance: &InstanceRef,
    cause: &'static str,
) {
    let request = machine_browser::request_id("browser-hibernate");
    machine_browser::hibernate_sent(machine_id, instance, &request, cause);
    let _ = state
        .machine_control
        .browser_command(
            connection,
            request,
            Command::Hibernate {
                instance: instance.clone(),
            },
            machine_browser::HIBERNATE_TIMEOUT,
        )
        .await;
}

/// Forward one instance-scoped command, only while the browser's Machine
/// still reports exactly the named instance and incarnation. Driving
/// commands (`launch`) need a live browser, the gate and an eligible
/// connection; hibernating is always the owner's to do.
pub async fn instance_command(
    state: &AppState,
    owner: &str,
    (browser_id, launch): (&str, bool),
    (machine_id, instance): (&str, &StandaloneInstanceRef),
    command: impl FnOnce(InstanceRef) -> Command,
    timeout: std::time::Duration,
) -> Result<Value, &'static str> {
    let row = if launch {
        launchable(state, owner, browser_id).await?
    } else {
        owned(state, owner, browser_id).await?
    };
    if row.machine_id != machine_id {
        return Err("browser_not_placed");
    }
    let key = key_of(owner, browser_id);
    let instance = instance.inbound(owner, browser_id)?;
    let observed = machine_browser::named_instance(state, &key, machine_id, &instance)?;
    if launch {
        destination::running(state, &observed.connection, &key)?;
    }
    if launch && !eligible_on(state, &observed.connection) {
        return Err("browser_machine_unavailable");
    }
    let command = command(instance);
    let request = machine_browser::request_id("browser");
    if let Command::Hibernate { instance } = &command {
        machine_browser::hibernate_sent(machine_id, instance, &request, "owner_request");
    }
    let event = state
        .machine_control
        .browser_command(&observed.connection, request, command, timeout)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "standalone browser command failed");
            "browser_command_failed"
        })?;
    Ok(json!({"machine_id": machine_id, "state": present(browser_id, &event)}))
}

/// The browser's state on its Machine: a current observation of a running
/// or stopping instance, else the Machine's own answer; `null` while the
/// Machine is unreachable.
pub async fn current_state(state: &AppState, owner: &str, row: &StandaloneBrowser) -> Value {
    let key = key_of(owner, &row.browser_id);
    let observed = state
        .browsers
        .state_on(&row.machine_id, key.as_str())
        .filter(|observed| state.machine_control.is_current(&observed.connection));
    if let Some(observed) = observed.filter(|observed| observed.live()) {
        return present(&row.browser_id, &observed.event);
    }
    match machine_browser::query_machine(state, &row.machine_id, &key).await {
        Some(event) => present(&row.browser_id, &event),
        None => Value::Null,
    }
}

/// The cached observation only (no Machine round trip), for the list.
pub fn cached_state(state: &AppState, owner: &str, row: &StandaloneBrowser) -> Value {
    let key = key_of(owner, &row.browser_id);
    state
        .browsers
        .state_on(&row.machine_id, key.as_str())
        .filter(|observed| state.machine_control.is_current(&observed.connection))
        .map_or(Value::Null, |observed| {
            present(&row.browser_id, &observed.event)
        })
}

/// Clear data: persist the request, then settle it with the Machine. A
/// pending request (this one or an earlier one) is retried with its own id.
pub async fn reset(
    state: &AppState,
    owner: &str,
    browser_id: &str,
    expected_profile_revision: u64,
) -> Result<Value, &'static str> {
    let key = key_of(owner, browser_id);
    let _lifecycle = state
        .browsers
        .lifecycle_lock(key.as_str())
        .lock_owned()
        .await;
    let row = owned(state, owner, browser_id).await?;
    if row.deleting() {
        return Err("browser_deleting");
    }
    let row = if row.pending_reset_request_id.is_some() {
        row
    } else {
        let store = state.store.as_ref().ok_or("unavailable")?;
        let request = format!(
            "sbrs-{}",
            &random_machine_token().map_err(logged("unavailable"))?[..16]
        );
        store
            .begin_standalone_browser_reset(
                owner,
                browser_id,
                (&request, expected_profile_revision),
            )
            .await
            .map_err(logged("unavailable"))??
    };
    match settle_reset(state, owner, &row).await? {
        ResetOutcome::Cleared(revision) => {
            Ok(json!({"cleared": true, "profile_revision": revision}))
        }
        ResetOutcome::Superseded(revision) => Err(if revision.is_some() {
            "browser_profile_changed"
        } else {
            "browser_reset_failed"
        }),
    }
}

enum ResetOutcome {
    Cleared(Option<u64>),
    Superseded(Option<u64>),
}

/// Settle the row's pending Clear data request with the Machine. `Err` while
/// it stays pending (Machine unreachable, busy, failed or uncertain).
async fn settle_reset(
    state: &AppState,
    owner: &str,
    row: &StandaloneBrowser,
) -> Result<ResetOutcome, &'static str> {
    let (Some(request), Some(expected)) = (
        row.pending_reset_request_id.clone(),
        row.pending_reset_expected_revision,
    ) else {
        return Ok(ResetOutcome::Cleared(None));
    };
    let key = key_of(owner, &row.browser_id);
    let connection = machine_browser::connection_for(state, &row.machine_id)
        .map_err(logged("browser_reset_pending"))?;
    let event = state
        .machine_control
        .browser_command(
            &connection,
            request.clone(),
            Command::Reset {
                account_id: key.clone(),
                expected_profile_revision: expected,
            },
            machine_browser::RESET_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, "standalone browser reset outcome unknown; kept pending");
            "browser_reset_pending"
        })?;
    if event.state != BrowserState::Hibernated || event.instance.account_id != key {
        return Err("browser_reset_pending");
    }
    let outcome = match event.reason {
        Some(Reason::OwnerRequest) | None => ResetOutcome::Cleared(event.profile_revision),
        Some(Reason::Superseded) => ResetOutcome::Superseded(event.profile_revision),
        _ => return Err("browser_reset_pending"),
    };
    let store = state.store.as_ref().ok_or("unavailable")?;
    store
        .settle_standalone_browser_reset(owner, &row.browser_id, &request, event.profile_revision)
        .await
        .map_err(logged("unavailable"))?;
    Ok(outcome)
}

/// Drive a fenced deletion: settle a pending Clear data request, then
/// revoke on the browser's Machine with the derived operation id, and
/// remove the row only on that revocation's terminal receipt from the
/// connection it was sent on. `Ok(true)` once the row is gone.
pub async fn drive_delete(
    state: &AppState,
    owner: &str,
    browser_id: &str,
) -> Result<bool, &'static str> {
    let key = key_of(owner, browser_id);
    state.browsers.cancel_account_viewers(key.as_str());
    let _lifecycle = state
        .browsers
        .lifecycle_lock(key.as_str())
        .lock_owned()
        .await;
    let row = match owned(state, owner, browser_id).await {
        Ok(row) => row,
        Err("browser_not_found") => return Ok(true),
        Err(code) => return Err(code),
    };
    let (Some(_), Some(operation_id)) = (row.deleting_ms, row.revoke_operation_id.clone()) else {
        return Ok(false);
    };
    // A viewer that attached before the fence is ended again under the lock.
    state.browsers.cancel_account_viewers(key.as_str());
    if row.pending_reset_request_id.is_some() {
        settle_reset(state, owner, &row).await?;
    }
    let connection = machine_browser::connection_for(state, &row.machine_id)
        .map_err(logged("browser_delete_pending"))?;
    let event = state
        .machine_control
        .browser_command(
            &connection,
            machine_browser::request_id("browser-revoke"),
            Command::Revoke {
                account_id: key.clone(),
                operation_id: operation_id.clone(),
            },
            machine_browser::RESET_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, "standalone browser revoke outcome unknown; kept deleting");
            "browser_delete_pending"
        })?;
    let confirmed = event.state == BrowserState::Hibernated
        && event.instance.account_id == key
        && matches!(event.reason, Some(Reason::Revoked) | None)
        && state.machine_control.is_current(&connection);
    if !confirmed {
        tracing::info!(reason = ?event.reason, "standalone browser revoke not confirmed; kept deleting");
        return Err("browser_delete_pending");
    }
    let store = state.store.as_ref().ok_or("unavailable")?;
    store
        .finish_standalone_browser_delete(owner, browser_id, &operation_id)
        .await
        .map_err(logged("unavailable"))
}

/// Resume every pending deletion and Clear data request: at start and then
/// periodically (a Machine that reconnects is retried on the next pass).
pub fn start(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let Some(state) = weak.upgrade() else { return };
            reconcile(&state).await;
            drop(state);
            tokio::time::sleep(RECONCILE_INTERVAL).await;
        }
    });
}

pub async fn reconcile(state: &AppState) {
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let pending = match store.standalone_browsers_pending().await {
        Ok(pending) => pending,
        Err(error) => {
            tracing::warn!(%error, "standalone browser reconciliation not read");
            return;
        }
    };
    for (owner, browser_id) in pending {
        let Ok(row) = owned(state, &owner, &browser_id).await else {
            continue;
        };
        if machine_browser::connection_for(state, &row.machine_id).is_err() {
            continue;
        }
        if row.deleting() {
            let _ = drive_delete(state, &owner, &browser_id).await;
        } else {
            let key = key_of(&owner, &browser_id);
            let _lifecycle = state
                .browsers
                .lifecycle_lock(key.as_str())
                .lock_owned()
                .await;
            if let Ok(row) = owned(state, &owner, &browser_id).await {
                let _ = settle_reset(state, &owner, &row).await;
            }
        }
    }
}

#[tokio::test]
async fn open_outside_pinned_machines_requires_guarded_variant() {
    use super::lifecycle_tests::{body, capability, created, fixture_state, machine, viewport};
    use crate::machine_protocol::machine_browser::{POLICY_VARIANT_PROTOCOL, PolicyVariant};
    let root = tempfile::tempdir().unwrap();
    let (state, _) = fixture_state(root.path()).await;
    let script = machine(&state, "alpha", 1);
    let row = created(&state, "owner", body("op-1", "alpha", None)).await;
    open(&state, "owner", &row.browser_id, viewport())
        .await
        .unwrap();
    assert!(matches!(
        script.commands.lock().first(),
        Some(Command::Open {
            policy_variant: Some(PolicyVariant::Guarded),
            ..
        })
    ));
    let key = key_of("owner", &row.browser_id);
    let mut obs = state.browsers.state_on("alpha", key.as_str()).unwrap();
    for variant in [None, Some(PolicyVariant::Default)] {
        obs.event.policy_variant = variant;
        state
            .browsers
            .record_authoritative(&obs.connection, &obs.event);
        assert_eq!(
            destination::running(&state, &obs.connection, &key),
            Err(destination::UNAVAILABLE)
        );
    }
    destination::reconcile(&state).await;
    assert!(matches!(
        script.commands.lock().last(),
        Some(Command::Hibernate { .. })
    ));
    for (protocol, guarded) in [
        (POLICY_VARIANT_PROTOCOL - 1, Some(true)),
        (POLICY_VARIANT_PROTOCOL, None),
        (POLICY_VARIANT_PROTOCOL, Some(false)),
    ] {
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let connection =
            state
                .machine_control
                .install("alpha".into(), "epoch".into(), false, protocol, tx);
        let mut cap = capability(1);
        cap.guarded_policy = guarded;
        state.browsers.connected(&connection, Some(cap));
        assert_eq!(
            open(&state, "owner", &row.browser_id, viewport())
                .await
                .err(),
            Some(destination::UNAVAILABLE)
        );
    }
}
