//! Bind browser admission to the current Machine connection and its signed runtime.
use super::*;
use crate::machine_protocol::machine_browser::{
    BrowserNetwork, POLICY_VARIANT_PROTOCOL, PolicyVariant,
};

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

const IPV4: Option<BrowserNetwork> = Some(BrowserNetwork::Ipv4OnlyV1);

/// The default variant can reach Anthropic, independent of account ownership.
/// Merely supporting per-unit confinement never proves an existing unit has it.
pub fn launch_network(
    state: &AppState,
    connection: &ConnectionToken,
) -> Result<Option<BrowserNetwork>, &'static str> {
    if guarded(state, connection.machine_id()) {
        return Ok(None);
    }
    if network::support_on(state, connection) != Some(true) {
        return Err(UNAVAILABLE);
    }
    Ok(IPV4)
}

pub fn policy(
    state: &AppState,
    connection: &ConnectionToken,
) -> Result<Option<PolicyVariant>, &'static str> {
    let machine = connection.machine_id();
    if launch_network(state, connection)?.is_some() {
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
    if !matches!(
        event.state,
        BrowserState::Starting | BrowserState::Detached | BrowserState::Attached
    ) {
        return Ok(());
    }
    if let Some(required) = policy(state, connection)? {
        if event.policy_variant != Some(required) {
            return Err(UNAVAILABLE);
        }
    } else if event.network != IPV4
        && !state
            .browsers
            .capability_on(connection)
            .is_some_and(|cap| cap.network == IPV4)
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
    let obs = state
        .browsers
        .state_on(connection.machine_id(), key.as_str())
        .filter(|obs| obs.connection.same(connection) && obs.running())
        .ok_or(UNAVAILABLE)?;
    reported(state, connection, &obs.event)
}

pub fn before_open(
    state: &AppState,
    connection: &ConnectionToken,
    key: &ProviderAccountId,
) -> Result<Option<PolicyVariant>, &'static str> {
    if let Some(obs) = state
        .browsers
        .state_on(connection.machine_id(), key.as_str())
        && obs.connection.same(connection)
        && obs.running()
    {
        reported(state, connection, &obs.event)?;
    }
    policy(state, connection)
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
