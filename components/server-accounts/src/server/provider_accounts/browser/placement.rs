//! Recheck durable identities independently of the member opening a panel.
use super::*;
use crate::store::provider_accounts::browser_placements::Placement;

/// Existing placements precede first-placement candidates. A shared
/// profile stays on its single Machine. Only admitted credentials constrain
/// the first choice, and an explicit target is never silently replaced.
/// Recheck the exact connection that will receive the command.
pub(super) async fn machine_for(
    state: &AppState,
    owner: &str,
    resolved: &Resolved,
    (pinned, gate): (Option<&str>, Option<&network::ShareGate>),
) -> Result<(String, ConnectionToken), &'static str> {
    let admitted = |machine: &str| gate.map_or(Ok(()), |gate| gate.check(state, machine));
    let admitted_on = |connection: &ConnectionToken| {
        if let Some(gate) = gate {
            gate.check_on(state, connection)?;
        }
        destination::policy(state, connection).map(|_| ())
    };
    let (account_id, account) = (&resolved.id, &resolved.account);
    let store = state.store.as_ref().ok_or("unavailable")?;
    let placements = store
        .browser_placements(owner, &resolved.key)
        .await
        .map_err(|error| {
            tracing::warn!(%error, "browser placement selection failed");
            "unavailable"
        })?;
    let identity_pinned = gate.is_some_and(|gate| !gate.pins.is_empty());
    let default =
        destination::default_machine(state).filter(|_| placements.is_empty() && !identity_pinned);
    if let Some(machine) = pinned {
        admitted(machine)?;
        if placed_on(&placements, machine).is_err() {
            let mut native = credential_machines(state, owner, (account_id, account)).await?;
            native.retain(|m| admitted(m).is_ok());
            if (default.as_deref() != Some(machine)
                && !first_machine_allowed(&placements, &native, machine))
                || (resolved.shared().is_some() && !placements.is_empty())
            {
                return Err("browser_not_placed");
            }
        }
        let Ok(connection) = connection_for(state, machine) else {
            admitted(machine)?;
            return Err("browser_machine_unavailable");
        };
        admitted_on(&connection)?;
        if !state
            .browsers
            .capability_on(&connection)
            .is_some_and(|capability| capability.available)
        {
            return Err("browser_machine_unavailable");
        }
        return Ok((machine.to_owned(), connection));
    }
    let single = resolved.shared().is_some() && !placements.is_empty();
    let mut candidates: Vec<String> = placements
        .into_iter()
        .map(|placement| placement.machine_id)
        .collect();
    candidates.extend(default);
    if !single {
        for machine in credential_machines(state, owner, (account_id, account)).await? {
            if admitted(&machine).is_ok() && !candidates.contains(&machine) {
                candidates.push(machine);
            }
        }
    }
    if candidates.is_empty() && identity_pinned {
        candidates = state.browsers.available_machines();
    }
    let mut seen_capable = false;
    let mut refused = None;
    for machine in candidates {
        let Some((connection, protocol)) = state.machine_control.connection_protocol(&machine)
        else {
            if let Err(code) = admitted(&machine) {
                refused.get_or_insert(code);
            }
            continue;
        };
        if let Err(code) = admitted_on(&connection) {
            refused.get_or_insert(code);
            continue;
        }
        if protocol < MACHINE_BROWSER_PROTOCOL_VERSION {
            continue;
        }
        match state.browsers.capability_on(&connection) {
            Some(capability) if capability.available => return Ok((machine, connection)),
            Some(_) => seen_capable = true,
            None => {}
        }
    }
    Err(if seen_capable {
        "browser_host_requirements"
    } else if let Some(code) = refused {
        code
    } else {
        "machine_unavailable"
    })
}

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

async fn pinned(
    state: &AppState,
    owner: &str,
    key: &ProviderAccountId,
) -> Option<Vec<&'static str>> {
    let store = state.store.as_ref()?;
    let registry = store.provider_accounts(owner).await.ok()?;
    if let Some(account) = registry.accounts.iter().find(|account| &account.id == key) {
        return Some(families::pins(&account.provider_id));
    }
    let shares = store.browser_shares(owner).await.ok()?;
    let Some(share) = shares.by_key(key) else {
        return Some(Vec::new());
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
        .is_none_or(|pin| families::pinned_machine_allowed(state, &pin, machine).is_err());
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
    if families::pinned_machine_allowed(state, &gate.pins, machine).is_ok() {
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
    let connection = connection_for(state, machine)?;
    let pending = store
        .begin_browser_retirement(owner, &key, machine, body.expected_profile_revision)
        .await
        .map_err(|error| {
            tracing::warn!(%error, %machine, "browser retirement claim failed");
            "unavailable"
        })?
        .ok_or("browser_identity_changed")?;
    let event = state
        .machine_control
        .browser_command(
            &connection,
            request_id("browser-retire"),
            Command::Revoke {
                account_id: key,
                operation_id: pending.operation_id,
            },
            RESET_TIMEOUT,
        )
        .await
        .map_err(|error| {
            tracing::warn!(%error, %machine, "browser retirement unconfirmed");
            "browser_command_failed"
        })?;
    commit(
        state,
        owner,
        &placement,
        pending.before_revision,
        &connection,
        &event,
    )
    .await?;
    Ok(resolved.state_json(machine, &event))
}

pub(super) async fn commit(
    state: &AppState,
    owner: &str,
    row: &Placement,
    before_revision: u64,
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
            .is_some_and(|revision| revision > before_revision && revision >= row.profile_revision)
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
async fn retirement_replays_original_revoke_only_for_a_restricted_placement() {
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
    // A lost first reply: the Controller restarts with only the persisted
    // operation and an inventory report of the post-revoke revision.
    let first = store
        .begin_browser_retirement("owner", &id, "beta", 1)
        .await
        .unwrap()
        .unwrap();
    store
        .record_browser_profile_revision("owner", &id, "beta", 2)
        .await
        .unwrap();
    let mut updated = store
        .browser_placements("owner", &id)
        .await
        .unwrap()
        .pop()
        .unwrap();
    updated.last_open_ms += 1;
    store
        .upsert_browser_placement("owner", &updated)
        .await
        .unwrap();
    let retry = store
        .begin_browser_retirement("owner", &id, "beta", 1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(retry.before_revision, 1);
    assert_eq!(retry.operation_id, first.operation_id);
    body.expected_profile_revision = 2;
    let answer = async {
        let Some(MachineCommand::Browser {
            request_id,
            browser:
                Command::Revoke {
                    account_id,
                    operation_id,
                },
        }) = rx.recv().await
        else {
            panic!("expected revocation")
        };
        assert_eq!(account_id, id);
        event.request_id = Some(request_id);
        assert_eq!(operation_id, first.operation_id);
        event.reason = None;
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
    store
        .upsert_browser_placement("owner", &updated)
        .await
        .unwrap();
    let fresh = store
        .begin_browser_retirement("owner", &id, "beta", 2)
        .await
        .unwrap()
        .unwrap();
    assert_ne!(fresh.operation_id, first.operation_id);
    assert_eq!(fresh.before_revision, 2);
}
