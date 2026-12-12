//! Recheck durable identities independently of the member opening a panel.
use super::*;
use crate::store::provider_accounts::browser_placements::Placement;

pub(super) fn start(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    let changed = Arc::clone(&state.browsers.admission_changed);
    tokio::spawn(async move {
        let mut startup = true;
        loop {
            {
                let Some(state) = weak.upgrade() else { return };
                destination::reconcile(&state).await;
                let Some(store) = &state.store else { return };
                if let Ok(machines) = store.browser_placement_machines().await {
                    for machine in machines {
                        if !startup && state.browsers.running_on(&machine).is_empty() {
                            continue;
                        }
                        if let Ok(rows) = store.browser_placements_on_machine(&machine).await {
                            for (owner, key) in rows {
                                reconcile(&state, &owner, &key, &machine, startup).await;
                            }
                        }
                    }
                    startup = false;
                }
            }
            tokio::select! {
                () = changed.notified() => {},
                () = tokio::time::sleep(std::time::Duration::from_secs(5)) => {},
            }
        }
    });
}

async fn pinned(state: &AppState, owner: &str, key: &ProviderAccountId) -> Option<bool> {
    let store = state.store.as_ref()?;
    let registry = store.provider_accounts(owner).await.ok()?;
    if let Some(account) = registry.accounts.iter().find(|account| &account.id == key) {
        return Some(families::provider_pinned(&account.provider_id));
    }
    let shares = store.browser_shares(owner).await.ok()?;
    let Some(share) = shares.by_key(key) else {
        return Some(false);
    };
    network::share_identities(&shares, &share.share_id, &registry)
        .ok()
        .map(|ids| families::pinned(&ids))
}

pub(super) async fn reconcile(
    state: &AppState,
    owner: &str,
    key: &ProviderAccountId,
    machine: &str,
    startup: bool,
) {
    let fence = state.browsers.share_lock(owner);
    let _guard = fence.lock().await;
    let restricted = pinned(state, owner, key)
        .await
        .is_none_or(|pin| families::pinned_machine_allowed(state, pin, machine).is_err());
    if startup && restricted {
        tracing::warn!(%machine, browser = %key.as_str(), "browser placement restricted by host policy or unreadable identity");
    }
    if let Some(observed) = state.browsers.state_on(machine, key.as_str())
        && observed.running()
        && restricted
    {
        state.browsers.cancel_viewer(machine, key.as_str());
        if let Err(error) = send_hibernate(state, &observed, "browser_machine_restricted").await {
            tracing::warn!(%error,%machine,"restricted browser stop pending");
        }
    }
}

pub(super) async fn retire(
    state: &AppState,
    owner: &str,
    account: &ProviderAccountId,
    body: &ResetBody,
) -> Result<Value, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let key = owned_account(state, owner, account).await?.key;
    let lifecycle = state.browsers.lifecycle_lock(key.as_str());
    let _dispatch = lifecycle.lock().await;
    let fence = state.browsers.share_lock(owner);
    let _guard = fence.lock().await;
    let resolved = authorize(state, owner, account, Authority::Reset).await?;
    if resolved.key != key || resolved.identity() != body.expected_browser {
        return Err("browser_identity_changed");
    }
    let machine = &body.machine_id;
    let gate = network::gate(state, &resolved)
        .await?
        .ok_or("unavailable")?;
    if families::pinned_machine_allowed(state, gate.anthropic, machine).is_ok() {
        return Err("browser_placement_allowed");
    }
    if shares::has_pending_navigation(state, owner, &key).await? {
        return Err("browser_navigation_pending");
    }
    let placement = store
        .browser_placements(owner, &key)
        .await
        .map_err(|error| {
            tracing::warn!(%error, %machine, "browser placement lookup failed");
            "unavailable"
        })?
        .into_iter()
        .find(|p| &p.machine_id == machine)
        .ok_or("browser_not_placed")?;
    if placement.profile_revision != body.expected_profile_revision {
        return Err("browser_identity_changed");
    }
    let connection = connection_for(state, machine)?;
    let operation_id = revocation::machine_operation_id(&format!(
        "retire:{owner}:{}:{machine}:{}",
        key.as_str(),
        placement.last_open_ms
    ));
    let event = state
        .machine_control
        .browser_command(
            &connection,
            request_id("browser-retire"),
            Command::Revoke {
                account_id: key,
                operation_id,
            },
            RESET_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, %machine, "browser retirement unconfirmed");
            "browser_command_failed"
        })?;
    commit(state, owner, &placement, &connection, &event).await?;
    Ok(resolved.state_json(machine, &event))
}

pub(super) async fn commit(
    state: &AppState,
    owner: &str,
    row: &Placement,
    connection: &ConnectionToken,
    event: &StateEvent,
) -> Result<(), &'static str> {
    // A replay of this same operation returns a terminal observation without a reason.
    if !state.machine_control.is_current(connection)
        || connection.machine_id() != row.machine_id
        || event.instance.account_id != row.account_id
        || event.state != BrowserState::Hibernated
        || !matches!(event.reason, Some(Reason::Revoked) | None)
        || !event
            .profile_revision
            .is_some_and(|revision| revision > row.profile_revision)
    {
        return Err("browser_revocation_unconfirmed");
    }
    state.browsers.record_authoritative(connection, event);
    state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .remove_browser_placement(owner, &row.account_id, &row.machine_id)
        .await
        .map_err(|error| {
            tracing::warn!(%error, machine = %row.machine_id, "revoked browser placement retained");
            "unavailable"
        })
}

/// The Machines a first open may choose from: connected on the browser
/// protocol with an available browser capability on that connection, and
/// admitted by the share's gate for a share.
pub(super) fn capable_machines(
    browsers: &coordinator::Coordinator,
    control: &crate::machine_control::MachineControl,
    admitted: impl Fn(&str) -> bool,
) -> Vec<Value> {
    browsers
        .available_machines()
        .into_iter()
        .filter(|machine| {
            control
                .connection_protocol(machine)
                .is_some_and(|(_, protocol)| protocol >= MACHINE_BROWSER_PROTOCOL_VERSION)
                && admitted(machine)
        })
        .map(|machine_id| json!({ "machine_id": machine_id }))
        .collect()
}

#[tokio::test]
async fn retirement_dispatches_revoke_only_for_a_restricted_placement() {
    use crate::machine_protocol::{MachineCommand, MachineEvent, machine_browser::Event};
    let dir = tempfile::tempdir().unwrap();
    let (state, store) =
        navigate_tests::restricted_state(dir.path(), &["claude-code=alpha".into()]).await;
    let id = navigate_tests::add_account(&store, "add", "claude-code", "Test").await;
    let (_, instance) =
        super::tests::two_machine_browsers(&state.machine_control, &state.browsers, &id);
    let mut event = state.browsers.state_on("beta", id.as_str()).unwrap().event;
    let (tx, mut rx) = tokio::sync::mpsc::unbounded_channel();
    let connection = state.machine_control.install(
        "beta".into(),
        "new".into(),
        false,
        crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
        tx,
    );
    state.browsers.connected(&connection, None);
    let mut body = ResetBody {
        retire_placement: true,
        dataset: None,
        machine_id: "alpha".into(),
        expected_profile_revision: 1,
        expected_browser: "own".into(),
    };
    for machine in ["alpha", "beta"] {
        store
            .upsert_browser_placement(
                "owner",
                &Placement {
                    account_id: id.clone(),
                    machine_id: machine.into(),
                    instance_id: instance.instance_id.clone(),
                    profile_revision: 1,
                    last_open_ms: 1,
                },
            )
            .await
            .unwrap();
    }
    assert_eq!(
        retire(&state, "owner", &id, &body).await.err(),
        Some("browser_placement_allowed")
    );
    body.machine_id = "beta".into();
    let answer = async {
        let Some(MachineCommand::Browser {
            request_id,
            browser: Command::Revoke { account_id, .. },
        }) = rx.recv().await
        else {
            panic!("expected revocation")
        };
        assert_eq!(account_id, id);
        event.request_id = Some(request_id);
        event.reason = Some(Reason::Revoked);
        event.state = BrowserState::Hibernated;
        event.profile_revision = Some(2);
        state.machine_control.record_remote(
            &connection,
            MachineEvent::Browser {
                browser: Event::State(event),
            },
        );
    };
    let (result, ()) = tokio::join!(retire(&state, "owner", &id, &body), answer);
    result.unwrap();
    let remaining = store.browser_placements("owner", &id).await.unwrap();
    assert_eq!(remaining.len(), 1);
    assert_eq!(remaining[0].machine_id, "alpha");
}
