//! Bind browser admission to the current Machine connection and its signed runtime.
use super::*;
use crate::machine_protocol::machine_browser::{POLICY_VARIANT_PROTOCOL, PolicyVariant};

pub const UNAVAILABLE: &str = "browser_destination_guard_unavailable";

pub fn default_machine(state: &AppState) -> Option<String> {
    let machine = state
        .service_config
        .get(&crate::config::schema::BROWSERS_DEFAULT_MACHINE);
    (!machine.is_empty()).then_some(machine)
}

pub fn guarded(state: &AppState, machine: &str) -> bool {
    !state
        .supervisor
        .vendor_request_allowed(families::PROVIDER, machine)
}

pub fn policy(
    state: &AppState,
    connection: &ConnectionToken,
) -> Result<Option<PolicyVariant>, &'static str> {
    let machine = connection.machine_id();
    if !guarded(state, machine) {
        return Ok(None);
    }
    if state
        .machine_control
        .connection_protocol(machine)
        .is_some_and(|(current, protocol)| {
            current.same(connection) && protocol >= POLICY_VARIANT_PROTOCOL
        })
        && state
            .browsers
            .capability_on(connection)
            .is_some_and(|cap| cap.available && cap.guarded_policy == Some(true))
    {
        return Ok(Some(PolicyVariant::Guarded));
    }
    Err(UNAVAILABLE)
}

pub fn reported(
    state: &AppState,
    connection: &ConnectionToken,
    event: &StateEvent,
) -> Result<(), &'static str> {
    if matches!(
        event.state,
        BrowserState::Starting | BrowserState::Detached | BrowserState::Attached
    ) && let Some(required) = policy(state, connection)?
        && event.policy_variant != Some(required)
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

pub fn running(
    state: &AppState,
    connection: &ConnectionToken,
    key: &ProviderAccountId,
) -> Result<(), &'static str> {
    if let Some(required) = policy(state, connection)?
        && !state
            .browsers
            .state_on(connection.machine_id(), key.as_str())
            .is_some_and(|obs| {
                obs.connection.same(connection)
                    && obs.running()
                    && obs.event.policy_variant == Some(required)
            })
    {
        return Err(UNAVAILABLE);
    }
    Ok(())
}

/// Includes standalone browsers, which have no account placement row.
pub async fn reconcile(state: &AppState) {
    for observed in state.browsers.all_running() {
        if reported(state, &observed.connection, &observed.event).is_err() {
            state.browsers.cancel_viewer(
                &observed.machine_id,
                observed.event.instance.account_id.as_str(),
            );
            if let Err(error) = send_hibernate(state, &observed, UNAVAILABLE).await {
                tracing::warn!(%error,"unguarded browser stop pending");
            }
        }
    }
}
