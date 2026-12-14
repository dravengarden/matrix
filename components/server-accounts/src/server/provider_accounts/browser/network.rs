//! Network admission follows the profile key. A shared profile always
//! needs IPv4, including after a member leaves and its cookies remain.
//! Machine-wide guarantees and per-incarnation evidence are distinct.
use super::{BrowserAccount, Resolved, families};
use crate::machine_control::{BrowserInventory, ConnectionToken};
use crate::machine_protocol::machine_browser::{
    BrowserNetwork, Capability, InstanceRef, StateEvent,
};
use crate::machine_protocol::{
    BROWSER_PER_UNIT_PROTOCOL_VERSION, MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION,
};
use crate::provider_account::{named_only, native_only};
use crate::server::AppState;
use crate::store::MachineRecord;
use crate::store::provider_accounts::browser_shares::{self, Member, Shares};
use crate::store::provider_accounts::{Account, Registry};
use cowboy_provider_sdk::RuntimeNetworkPolicy;

/// The share's browser lives (or would be placed) on a Machine that cannot
/// host one of its identities.
pub const MACHINE_UNSUPPORTED: &str = "browser_share_machine_unsupported";
/// Whether a Machine can host the share could not be determined now (a
/// Machine not connected, an unreadable inventory or an unresolved
/// Provider): retry, nothing changed.
pub const MACHINE_UNKNOWN: &str = "browser_share_machine_unknown";

const IPV4: Option<BrowserNetwork> = Some(BrowserNetwork::Ipv4OnlyV1);
const UNAVAILABLE: &str = "browser_machine_unavailable";
const HOST: &str = "browser_host_requirements";

fn supports(cap: &Capability, protocol: u16) -> bool {
    cap.available
        && ((cap.network == IPV4 && protocol >= MACHINE_BROWSER_NETWORK_PROTOCOL_VERSION)
            || (protocol >= BROWSER_PER_UNIT_PROTOCOL_VERSION
                && cap.supports_ipv4_only == Some(true)))
}

pub(super) fn support_on(state: &AppState, connection: &ConnectionToken) -> Option<bool> {
    let (current, protocol) = state
        .machine_control
        .connection_protocol(connection.machine_id())?;
    if !current.same(connection) {
        return None;
    }
    let cap = state.browsers.capability_on(connection)?;
    Some(supports(&cap, protocol))
}

fn support(state: &AppState, machine: &str) -> Option<bool> {
    let (connection, _) = state.machine_control.connection_protocol(machine)?;
    support_on(state, &connection)
}

/// Only current members can pin the share to a native sign-in Machine.
/// Former members and their bindings never relax its network policy.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
struct Needs {
    pinned: Vec<String>,
}

fn admission(
    needs: &Needs,
    supported: Option<bool>,
    native_allowed: impl Fn(&str) -> Option<bool>,
) -> Result<(), &'static str> {
    if supported == Some(false) {
        return Err(MACHINE_UNSUPPORTED);
    }
    let mut unknown = supported.is_none();
    for provider in &needs.pinned {
        match native_allowed(provider) {
            Some(true) => {}
            Some(false) => return Err(MACHINE_UNSUPPORTED),
            None => unknown = true,
        }
    }
    if unknown {
        return Err(MACHINE_UNKNOWN);
    }
    Ok(())
}

/// One identity a share's browser serves: its family (`None` when it has
/// none in the table), the Provider of its named account (`None` for a
/// legacy card or a deleted account), and whether it is a current member
/// that signs in only where its native login may run.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Identity {
    pub family: Option<String>,
    pub provider: Option<String>,
    pub pinned: bool,
}

fn account<'a>(registry: &'a Registry, member: &Member) -> Option<&'a Account> {
    let Member::Account(member) = member;
    registry
        .accounts
        .iter()
        .find(|account| account.id == member.account_id)
}

/// The identity of `member` as a share's browser serves it; `current`:
/// it is a member now (a former member retains its family pin only).
pub fn identity_of(
    member: &Member,
    family: Option<String>,
    registry: &Registry,
    current: bool,
) -> Identity {
    let provider = account(registry, member).map(|account| account.provider_id.clone());
    let pinned = current
        && provider
            .as_deref()
            .is_some_and(|provider| named_only(provider) || native_only(provider));
    Identity {
        family,
        provider,
        pinned,
    }
}

/// The identities share `share_id`'s browser serves: its current members
/// (each with the family recorded at join) and every identity whose family
/// is bound to its profile, including a retired legacy card's. A binding
/// whose member cannot be read otherwise may hold any identity's cookies:
/// the share is `browser_share_machine_unknown` until it is readable again or
/// a confirmed reset releases it.
pub fn share_identities(
    shares: &Shares,
    share_id: &str,
    registry: &Registry,
) -> Result<Vec<Identity>, &'static str> {
    // A retired card's binding is a known identity of its own family (its
    // network needs still apply); any other unreadable one may be anything.
    let mut retired = Vec::new();
    for row in shares
        .unreadable_bindings
        .iter()
        .filter(|row| row.share_id == share_id)
    {
        row.retired_card().ok_or(MACHINE_UNKNOWN)?;
        retired.push(Identity {
            family: Some(row.family.clone()),
            provider: None,
            pinned: false,
        });
    }
    let current = shares
        .members_of(share_id)
        .into_iter()
        .map(|row| identity_of(&row.member, Some(row.family.clone()), registry, true));
    let bound = shares
        .bindings
        .iter()
        .filter(|row| row.share_id == share_id)
        .map(|row| identity_of(&row.member, Some(row.family.clone()), registry, false));
    Ok(current.chain(bound).chain(retired).collect())
}

/// Whether `provider` is an active Agent Provider installation on
/// `machine_id` (a Plugin of another kind under that id never is): `None`
/// when the Machine's reported Plugin inventory is absent or unreadable,
/// so a retry is asked for instead of another group.
fn installed(machines: &[MachineRecord], machine_id: &str, provider: &str) -> Option<bool> {
    if !machines
        .iter()
        .any(|machine| machine.id == machine_id && !machine.revoked)
    {
        return Some(false);
    }
    active_provider(machines, machine_id, provider)
        .ok()
        .map(|plugin| plugin.is_some())
}

/// A missing catalog entry cannot stand in for a malformed inventory.
fn active_provider(
    machines: &[MachineRecord],
    machine_id: &str,
    provider: &str,
) -> Result<Option<crate::machine_protocol::PluginInventory>, &'static str> {
    let machine = machines
        .iter()
        .find(|machine| machine.id == machine_id && !machine.revoked)
        .ok_or(UNAVAILABLE)?;
    let inventory = machine
        .inventory
        .get("plugins")
        .or_else(|| machine.inventory.get("providers"))
        .ok_or(UNAVAILABLE)?;
    let plugins: Vec<crate::machine_protocol::PluginInventory> =
        serde_json::from_value(inventory.clone()).map_err(|error| {
            tracing::warn!(%error,machine_id,"unreadable browser Machine inventory");
            UNAVAILABLE
        })?;
    let mut candidates = plugins.into_iter().filter(|plugin| {
        plugin.plugin_id == provider
            && plugin.plugin_kind == cowboy_plugin_sdk::PluginKind::AgentProvider
            && plugin.state == crate::machine_protocol::PluginInstallationState::Active
    });
    let active = candidates.next();
    if candidates.next().is_some() {
        return Err(UNAVAILABLE);
    }
    Ok(active)
}

/// The Machine check of a share's browser: its needs and the Machine
/// inventory (read once, only when a member pins its Machine; `None` when
/// it could not be read).
pub struct ShareGate {
    pub(super) pins: Vec<&'static str>,
    needs: Needs,
    machines: Option<Vec<MachineRecord>>,
}

impl ShareGate {
    pub async fn load(state: &AppState, owner: &str, share_id: &str) -> Result<Self, &'static str> {
        let store = state.store.as_ref().ok_or("unavailable")?;
        let (registry, shares) = (
            store.provider_accounts(owner).await,
            store.browser_shares(owner).await,
        );
        let (Ok(registry), Ok(shares)) = (registry, shares) else {
            return Err(MACHINE_UNKNOWN);
        };
        let identities = share_identities(&shares, share_id, &registry)?;
        Self::for_identities(state, &identities).await
    }

    pub async fn for_identities(
        state: &AppState,
        identities: &[Identity],
    ) -> Result<Self, &'static str> {
        let mut needs = Needs::default();
        for identity in identities {
            if identity.pinned
                && let Some(provider) = &identity.provider
                && !needs.pinned.contains(provider)
            {
                needs.pinned.push(provider.clone());
            }
        }
        let machines = if needs.pinned.is_empty() {
            None
        } else {
            let store = state.store.as_ref().ok_or("unavailable")?;
            store.list_machines().await.ok()
        };
        Ok(Self {
            pins: families::pinned(identities),
            needs,
            machines,
        })
    }

    /// Whether the share's browser may live on `machine_id` now, as its
    /// current connection reports; what a read shows and a join preflight.
    pub fn check(&self, state: &AppState, machine_id: &str) -> Result<(), &'static str> {
        self.admit(state, machine_id, support(state, machine_id))
    }

    /// Whether the share's browser may be opened, attached or driven over
    /// exactly `connection`: its capability as that connection itself
    /// reported, so a replacement connection is never vouched for by its
    /// predecessor's capability.
    pub fn check_on(
        &self,
        state: &AppState,
        connection: &ConnectionToken,
    ) -> Result<(), &'static str> {
        self.admit(
            state,
            connection.machine_id(),
            support_on(state, connection),
        )
    }

    fn admit(
        &self,
        state: &AppState,
        machine_id: &str,
        supported: Option<bool>,
    ) -> Result<(), &'static str> {
        families::pinned_machine_allowed(state, &self.pins, machine_id)?;
        admission(&self.needs, supported, |provider| {
            let machines = self.machines.as_deref()?;
            Some(
                state.supervisor.runtime_allowed(provider, machine_id)
                    && installed(machines, machine_id, provider)?,
            )
        })
    }
}

/// Resolve a Provider against its exact installed generation. Only a
/// confirmed absence permits the signed catalog fallback.
fn own_policy(
    state: &AppState,
    connection: &ConnectionToken,
    provider: &str,
) -> Result<(Option<BrowserNetwork>, Option<BrowserInventory>), &'static str> {
    use crate::machine_protocol::{PluginInstallationState, PluginInventory};
    use cowboy_plugin_sdk::PluginKind;

    if named_only(provider) {
        return Ok((IPV4, None));
    }
    let inventory = state
        .machine_control
        .browser_inventory_on(connection, provider)
        .ok_or(UNAVAILABLE)?;
    let required = match &inventory.plugin {
        None
        | Some(PluginInventory {
            plugin_kind: PluginKind::AgentProvider,
            state: PluginInstallationState::Missing,
            ..
        }) => state
            .provider_catalog
            .declares_ipv4_only(provider)
            .ok_or(UNAVAILABLE)?,
        Some(PluginInventory {
            plugin_kind: PluginKind::AgentProvider,
            state: PluginInstallationState::Active,
            plugin_version,
            generation_digest,
            ..
        }) => {
            let package = state
                .provider_catalog
                .package(provider, plugin_version, generation_digest)
                .ok_or(UNAVAILABLE)?;
            package.manifest.runtime.network == Some(RuntimeNetworkPolicy::Ipv4OnlyV1)
        }
        // Failed and incompatible installations can still name a generation.
        Some(_) => return Err(UNAVAILABLE),
    };
    Ok((
        required.then_some(BrowserNetwork::Ipv4OnlyV1),
        Some(inventory),
    ))
}

/// An own-account gate stores identity only. Resolve each candidate against
/// the current connection's live report, including after placement awaits.
pub enum Gate {
    Shared(ShareGate),
    Own {
        pins: Vec<&'static str>,
        provider: String,
    },
}

pub async fn gate(state: &AppState, resolved: &Resolved) -> Result<Gate, &'static str> {
    if let Some(share) = &resolved.share {
        return Ok(Gate::Shared(
            ShareGate::load(state, &resolved.owner, &share.share_id).await?,
        ));
    }
    let BrowserAccount::Named(account) = &resolved.account else {
        return Err(UNAVAILABLE);
    };
    Ok(Gate::Own {
        pins: families::pins(&account.provider_id),
        provider: account.provider_id.clone(),
    })
}

impl Gate {
    pub fn pins(&self) -> &[&'static str] {
        match self {
            Self::Shared(share) => &share.pins,
            Self::Own { pins, .. } => pins,
        }
    }

    pub fn check(&self, state: &AppState, machine: &str) -> Result<(), &'static str> {
        if let Self::Shared(share) = self {
            return share.check(state, machine);
        }
        families::pinned_machine_allowed(state, self.pins(), machine)?;
        let (conn, _) = state
            .machine_control
            .connection_protocol(machine)
            .ok_or(UNAVAILABLE)?;
        self.policy(state, &conn).map(|_| ())
    }

    pub fn policy(
        &self,
        state: &AppState,
        connection: &ConnectionToken,
    ) -> Result<Option<BrowserNetwork>, &'static str> {
        self.selection(state, connection).map(|(policy, _)| policy)
    }

    pub fn selection(
        &self,
        state: &AppState,
        connection: &ConnectionToken,
    ) -> Result<(Option<BrowserNetwork>, Option<BrowserInventory>), &'static str> {
        match self {
            Self::Shared(share) => {
                share.check_on(state, connection)?;
                Ok((IPV4, None))
            }
            Self::Own { provider, pins } => {
                families::pinned_machine_allowed(state, pins, connection.machine_id())?;
                let cap = state
                    .browsers
                    .capability_on(connection)
                    .ok_or(UNAVAILABLE)?;
                if !cap.available {
                    return Err(HOST);
                }
                let (required, inventory) = if cap.network == IPV4 {
                    (IPV4, None)
                } else {
                    own_policy(state, connection, provider)?
                };
                let supported = support_on(state, connection).ok_or(UNAVAILABLE)?;
                let required = if super::destination::guarded(state, connection.machine_id()) {
                    required
                } else {
                    IPV4
                };
                if required == IPV4 && !supported {
                    return Err(HOST);
                }
                Ok((required, inventory))
            }
        }
    }

    pub fn verify(
        &self,
        state: &AppState,
        connection: &ConnectionToken,
        event: &StateEvent,
    ) -> Result<Option<BrowserInventory>, &'static str> {
        let (policy, inventory) = self.selection(state, connection)?;
        let cap = state
            .browsers
            .capability_on(connection)
            .ok_or(UNAVAILABLE)?;
        if policy == IPV4 && cap.network != IPV4 && event.network != IPV4 {
            return Err(match self {
                Self::Shared(_) => MACHINE_UNSUPPORTED,
                Self::Own { .. } => HOST,
            });
        }
        Ok(inventory)
    }

    /// No awaits between reading the latest observation and enqueue.
    pub fn verify_target(
        &self,
        state: &AppState,
        resolved: &Resolved,
        connection: &ConnectionToken,
        target: &InstanceRef,
    ) -> Result<Option<BrowserInventory>, &'static str> {
        let observed =
            super::named_instance(state, &resolved.key, connection.machine_id(), target)?;
        if !observed.connection.same(connection) {
            return Err(UNAVAILABLE);
        }
        if !observed.running() {
            return Err("browser_not_running");
        }
        let inventory = self.verify(state, connection, &observed.event)?;
        super::destination::running(state, connection, &resolved.key)?;
        Ok(inventory)
    }
}

/// A capability alone cannot authorize driving a survivor. Check the
/// observed incarnation after the asynchronous inventory reads.
pub async fn admitted_on(
    state: &AppState,
    resolved: &Resolved,
    connection: &ConnectionToken,
    target: &InstanceRef,
) -> Result<(), &'static str> {
    gate(state, resolved)
        .await?
        .verify_target(state, resolved, connection, target)
        .map(|_| ())
}

/// Why `member` may not join share `share_id` now, if it may not: the
/// prospective share (the incoming member with the current members and
/// bindings) cannot be hosted on a Machine the share's browser already
/// lives on. Run under the owner's share fence, which every placement of a
/// share also holds, so no placement lands between this check and the join.
/// An unknown account or family is left to the registry writer, which
/// refuses it with its own code.
pub async fn join_refusal(
    state: &AppState,
    owner: &str,
    (member, share_id): (&Member, &str),
) -> Result<(), &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store
        .provider_accounts(owner)
        .await
        .map_err(|_| MACHINE_UNKNOWN)?;
    let Some(family) = browser_shares::family_of(member, &registry) else {
        return Ok(());
    };
    let placements = store
        .browser_placements(owner, &browser_shares::share_key(owner, share_id))
        .await
        .map_err(|_| MACHINE_UNKNOWN)?;
    if placements.is_empty() {
        return Ok(());
    }
    let shares = store
        .browser_shares(owner)
        .await
        .map_err(|_| MACHINE_UNKNOWN)?;
    let mut identities = share_identities(&shares, share_id, &registry)?;
    identities.push(identity_of(member, Some(family), &registry, true));
    let gate = ShareGate::for_identities(state, &identities).await?;
    for placement in placements {
        gate.check(state, &placement.machine_id)?;
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn card(family: &str) -> Identity {
        Identity {
            family: Some(family.to_owned()),
            provider: None,
            pinned: false,
        }
    }

    fn named(family: &str, provider: &str, pinned: bool) -> Identity {
        Identity {
            family: Some(family.to_owned()),
            provider: Some(provider.to_owned()),
            pinned,
        }
    }

    #[tokio::test]
    async fn share_with_pinned_member_or_binding_fails_closed() {
        let root = tempfile::tempdir().unwrap();
        let (state, _) = super::super::navigate_tests::fixture_state(root.path()).await;
        for identity in [
            named("anthropic", "claude-code", true),
            named("anthropic", "claude-code", false),
            card("anthropic"),
        ] {
            let gate = ShareGate::for_identities(&state, &[card("openai"), identity])
                .await
                .unwrap();
            assert_eq!(gate.check(&state, "alpha"), Err(families::RESTRICTED));
        }
        assert!(families::pinned(&[card("openai")]).is_empty());
    }

    #[test]
    fn every_share_requires_ipv4_even_without_members_or_bindings() {
        let needs = Needs::default();
        assert_eq!(admission(&needs, None, |_| None), Err(MACHINE_UNKNOWN));
        assert_eq!(
            admission(&needs, Some(false), |_| None),
            Err(MACHINE_UNSUPPORTED)
        );
        assert_eq!(admission(&needs, Some(true), |_| None), Ok(()));
    }

    #[test]
    fn a_pinned_member_needs_its_native_login_machine() {
        let needs = Needs {
            pinned: vec!["antigravity".to_owned()],
        };
        assert_eq!(admission(&needs, Some(true), |_| Some(true)), Ok(()));
        assert_eq!(
            admission(&needs, Some(true), |_| Some(false)),
            Err(MACHINE_UNSUPPORTED)
        );
        // An unreadable inventory is retried, never taken as allowed.
        assert_eq!(
            admission(&needs, Some(true), |_| None),
            Err(MACHINE_UNKNOWN)
        );
        // Its native login alone never admits a Machine without enforcement.
        assert_eq!(
            admission(&needs, Some(false), |_| Some(true)),
            Err(MACHINE_UNSUPPORTED)
        );
    }

    #[test]
    fn an_unreadable_inventory_is_unknown_and_a_missing_installation_is_not() {
        let record = |inventory: serde_json::Value| MachineRecord {
            id: "ovh".to_owned(),
            display_name: "OVH".to_owned(),
            connection_mode: "outbound".to_owned(),
            platform: "linux".to_owned(),
            architecture: "x86_64".to_owned(),
            status: "online".to_owned(),
            inventory,
            last_seen_at_ms: None,
            revoked: false,
            fingerprint: None,
        };
        let empty = [record(serde_json::json!({"plugins": []}))];
        assert_eq!(installed(&empty, "ovh", "antigravity"), Some(false));
        assert_eq!(installed(&empty, "hawk", "antigravity"), Some(false));
        let absent = [record(serde_json::json!({}))];
        assert_eq!(installed(&absent, "ovh", "antigravity"), None);
        let garbled = [record(serde_json::json!({"plugins": "garbled"}))];
        assert_eq!(installed(&garbled, "ovh", "antigravity"), None); // Only an active Agent Provider installation counts.
        let plugin = |kind: &str| {
            serde_json::json!({"plugins": [{
                "plugin_id": "antigravity", "plugin_version": "1.0.0", "plugin_kind": kind,
                "generation_digest": "d", "contract_fingerprint": "f", "state": "active"}]})
        };
        let provider = [record(plugin("agent_provider"))];
        assert_eq!(installed(&provider, "ovh", "antigravity"), Some(true));
        let other = [record(plugin("workspace_extension"))];
        assert_eq!(installed(&other, "ovh", "antigravity"), Some(false));
    }

    #[test]
    fn an_unreadable_binding_keeps_its_share_unknown_until_released() {
        use crate::store::provider_accounts::browser_shares::UnreadableBinding;
        let registry = Registry::default();
        let mut shares = Shares::default();
        assert_eq!(share_identities(&shares, "s", &registry), Ok(Vec::new()));
        shares.unreadable_bindings.push(UnreadableBinding {
            share_id: "s".into(),
            family: "google".into(),
            member: "account:garbled".into(),
        });
        assert_eq!(
            share_identities(&shares, "s", &registry),
            Err(MACHINE_UNKNOWN)
        );
        // Another share is unaffected.
        assert_eq!(share_identities(&shares, "t", &registry), Ok(Vec::new()));
    }

    #[test]
    fn a_retired_card_binding_is_a_known_identity_of_its_own_family() {
        use crate::store::provider_accounts::browser_shares::UnreadableBinding;
        let registry = Registry::default();
        let mut shares = Shares::default();
        shares.unreadable_bindings.push(UnreadableBinding {
            share_id: "s".into(),
            family: "anthropic".into(),
            member: "card:anthropic".into(),
        });
        assert_eq!(
            share_identities(&shares, "s", &registry),
            Ok(vec![Identity {
                family: Some("anthropic".into()),
                provider: None,
                pinned: false,
            }])
        );
        // A card member under another family is no card identity.
        shares.unreadable_bindings.push(UnreadableBinding {
            share_id: "t".into(),
            family: "openai".into(),
            member: "card:anthropic".into(),
        });
        assert_eq!(
            share_identities(&shares, "t", &registry),
            Err(MACHINE_UNKNOWN)
        );
    }
}
