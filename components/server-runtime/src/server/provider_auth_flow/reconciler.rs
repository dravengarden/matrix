//! The one Provider credential delivery reconciler, driven by durable state.
//!
//! Every successful delivery records a per-Machine acknowledgement in its
//! credential scope (`ProviderAuthService::record_delivery`). Periodically,
//! and when nudged (a Machine connected or reported its inventory), one loop
//! sends the current generation of every Service-held credential (the root
//! vault and each portable account) to each connected, enrolled Machine whose
//! acknowledgement is missing, and recomputes the scope's distribution state
//! from the acknowledgements. A recipient that fails backs off in memory,
//! keyed by Machine id (not by connection), up to an hour; a new connection
//! of that Machine resets it. Automatic repairs of a failed projection go
//! through this loop too: an inventory contradicting an acknowledgement only
//! forgets it, so a Machine reporting the same failure keeps its backoff. Nothing is owned per task:
//! an acknowledgement or a newer generation simply ends the resends.
use super::*;
use std::collections::{BTreeSet, HashMap};
use std::sync::LazyLock;
use std::time::Instant;

const TICK: Duration = Duration::from_secs(10);
const DELAYS: [Duration; 6] = [
    Duration::from_secs(5),
    Duration::from_secs(15),
    Duration::from_secs(60),
    Duration::from_secs(300),
    Duration::from_secs(900),
    Duration::from_secs(3600),
];

type Key = (String, crate::provider_account::ProviderAccountId, String);

/// Failed recipients: the generation that failed, failures, next attempt.
#[derive(Default)]
struct Backoff {
    entries: HashMap<Key, (u64, usize, Instant)>,
}

impl Backoff {
    fn due(&self, key: &Key, generation: u64, now: Instant) -> bool {
        match self.entries.get(key) {
            Some((failed, _, next)) if *failed == generation => now >= *next,
            _ => true,
        }
    }

    fn failed(&mut self, key: Key, generation: u64, now: Instant) {
        let failures = match self.entries.get(&key) {
            Some((failed, failures, _)) if *failed == generation => failures + 1,
            _ => 1,
        };
        let delay = DELAYS[(failures - 1).min(DELAYS.len() - 1)];
        self.entries
            .insert(key, (generation, failures, now + delay));
    }

    fn succeeded(&mut self, key: &Key) {
        self.entries.remove(key);
    }

    fn reset_machine(&mut self, machine: &str) {
        self.entries.retain(|(failed, _, _), _| failed != machine);
    }
}

static BACKOFF: LazyLock<parking_lot::Mutex<Backoff>> = LazyLock::new(Default::default);
static NUDGE: LazyLock<tokio::sync::Notify> = LazyLock::new(tokio::sync::Notify::new);
static PENDING_CONTRADICTIONS: LazyLock<
    parking_lot::Mutex<BTreeMap<(String, String), crate::provider_service::ObservedDelivery>>,
> = LazyLock::new(Default::default);

/// A Machine's fresh inventory: forget each root acknowledgement it
/// contradicts (the Provider's projection failed, or it reports an older
/// generation than it acknowledged), then run a pass. The backoff of a
/// recipient that keeps reporting the same failed generation stays; only a
/// new connection (or a newer generation) makes it due sooner.
pub fn observe_inventory(
    state: &AppState,
    machine: &str,
    plugins: &[crate::machine_protocol::PluginInventory],
) {
    let contradicted = snapshot_contradicted_deliveries(state, machine, plugins);
    apply_contradicted_deliveries(state, machine, &contradicted);
}

/// Capture each recorded delivery acknowledgement contradicted by `plugins` at
/// the exact frame arrival point (before any subsequent credential receipt from
/// the same connection can advance the stored acknowledgement).
pub fn snapshot_contradicted_deliveries(
    state: &AppState,
    machine: &str,
    plugins: &[crate::machine_protocol::PluginInventory],
) -> Vec<(String, crate::provider_service::ObservedDelivery)> {
    let known = state.provider_auth.machine_deliveries_snapshot(machine);
    plugins
        .iter()
        .filter_map(|plugin| {
            let observed = known.get(&plugin.plugin_id)?;
            contradicts(plugin, observed.delivery.generation)
                .then(|| (plugin.plugin_id.clone(), observed.clone()))
        })
        .collect()
}

/// Forget only the exact delivery acknowledgements observed when the
/// contradicting inventory arrived, retaining any transient failures for
/// retry by the reconciler loop, then nudge the reconciler.
fn record_pending_contradiction(
    machine: &str,
    provider_id: &str,
    expected: &crate::provider_service::ObservedDelivery,
) {
    let mut pending = PENDING_CONTRADICTIONS.lock();
    let key = (machine.to_owned(), provider_id.to_owned());
    match pending.get(&key) {
        Some(existing) if existing.revision >= expected.revision => {}
        _ => {
            pending.insert(key, expected.clone());
        }
    }
}

fn clear_pending_contradiction_up_to(machine: &str, provider_id: &str, revision: u64) {
    let mut pending = PENDING_CONTRADICTIONS.lock();
    let key = (machine.to_owned(), provider_id.to_owned());
    if pending
        .get(&key)
        .is_some_and(|queued| queued.revision <= revision)
    {
        pending.remove(&key);
    }
}

pub fn apply_contradicted_deliveries(
    state: &AppState,
    machine: &str,
    contradicted: &[(String, crate::provider_service::ObservedDelivery)],
) {
    for (provider_id, expected) in contradicted {
        match state
            .provider_auth
            .forget_delivery_if(provider_id, machine, expected)
        {
            Ok(_) => clear_pending_contradiction_up_to(machine, provider_id, expected.revision),
            Err(error) => {
                tracing::warn!(%error, %machine, %provider_id, "forgetting a contradicted delivery acknowledgement; queuing retry");
                record_pending_contradiction(machine, provider_id, expected);
            }
        }
    }
    nudge(None);
}

fn drain_pending_contradictions(state: &AppState) {
    let entries: Vec<_> = {
        let pending = PENDING_CONTRADICTIONS.lock();
        if pending.is_empty() {
            return;
        }
        pending
            .iter()
            .map(|((machine, provider), expected)| {
                (machine.clone(), provider.clone(), expected.clone())
            })
            .collect()
    };
    for (machine, provider_id, expected) in entries {
        match state
            .provider_auth
            .forget_delivery_if(&provider_id, &machine, &expected)
        {
            Ok(_) => clear_pending_contradiction_up_to(&machine, &provider_id, expected.revision),
            Err(error) => {
                tracing::warn!(%error, %machine, %provider_id, "retrying contradicted delivery acknowledgement invalidation failed");
            }
        }
    }
}

/// Whether `plugin`'s report contradicts an acknowledgement of `generation`.
fn contradicts(plugin: &crate::machine_protocol::PluginInventory, generation: u64) -> bool {
    !failed_provider_auth_projection_ids(std::slice::from_ref(plugin)).is_empty()
        || plugin
            .auth_generation
            .is_some_and(|reported| reported < generation)
}

/// Capture the exact acknowledgement on frame arrival. A subsequent receipt
/// for the same generation has a new revision and survives delayed evidence.
pub fn observe_custody_removal(
    root: &crate::provider_service::ProviderAuthService,
    machine: &str,
    account: &crate::provider_account::ProviderAccountId,
    provider: &str,
    generation: u64,
    allowed: bool,
) {
    if !crate::provider_account::MACHINE_PINNED_CUSTODY_PROVIDERS.contains(&provider) {
        return;
    }
    let Some(scope) = root.existing_account(account) else {
        return;
    };
    let observed = scope.machine_deliveries_snapshot(machine).remove(provider);
    if observed
        .as_ref()
        .is_some_and(|o| o.delivery.generation != generation)
    {
        return;
    }
    let key = (machine.to_owned(), account.clone(), provider.to_owned());
    if allowed {
        BACKOFF.lock().succeeded(&key);
    }
    if let Some(observed) = observed {
        tokio::task::spawn_blocking(move || {
            if let Err(error) = scope.forget_delivery_if(&key.2, &key.0, &observed) {
                tracing::warn!(%error, "could not invalidate removed custody acknowledgement");
            }
            nudge(None);
        });
    } else if allowed {
        nudge(None);
    }
}

/// Run a pass soon; `machine` connected, so retry it at once.
pub fn nudge(machine: Option<&str>) {
    if let Some(machine) = machine {
        BACKOFF.lock().reset_machine(machine);
    }
    NUDGE.notify_one();
}

pub fn start(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    tokio::spawn(async move {
        loop {
            let Some(state) = weak.upgrade() else { return };
            if *state.shutdown.borrow() {
                return;
            }
            pass(&state).await;
            drop(state);
            tokio::select! {
                () = NUDGE.notified() => {}
                () = tokio::time::sleep(TICK) => {}
            }
        }
    });
}

/// The Service-held credential scopes and their current statuses.
fn scopes(
    state: &AppState,
) -> Vec<(
    crate::provider_account::ProviderAccountId,
    Arc<crate::provider_service::ProviderAuthService>,
    Vec<crate::provider_service::ProviderAuthenticationStatus>,
)> {
    let mut scopes = vec![(
        crate::provider_account::ProviderAccountId::default(),
        Arc::clone(&state.provider_auth),
        state.provider_auth.replica_statuses(),
    )];
    let mut named = BTreeMap::<_, Vec<_>>::new();
    for status in state.provider_auth.portable_account_statuses() {
        named
            .entry(status.account_id.clone())
            .or_default()
            .push(status);
    }
    for (account, statuses) in named {
        if let Some(scope) = state.provider_auth.existing_account(&account) {
            scopes.push((account, scope, statuses));
        }
    }
    scopes
}

async fn pass(state: &Arc<AppState>) {
    drain_pending_contradictions(state);
    let Some(store) = state.store.as_ref() else {
        return;
    };
    let Ok(recipients) = store.credential_recipients().await else {
        return;
    };
    let connected = state.machine_control.connected_machine_ids();
    for (account, scope, statuses) in scopes(state) {
        for status in statuses {
            let provider = status.provider_id.as_str();
            // Use the same set for sends, distribution state and session recovery.
            let recipients: Vec<_> = recipients
                .iter()
                .filter(|(machine, _)| {
                    let allowed = provider_accounts::portable::delivery_allowed(
                        &state.accounts, machine, provider, &account,
                    );
                    if !allowed {
                        tracing::debug!(%machine, %provider, reason = "not_pinned", "Skipping credential distribution");
                    }
                    allowed
                })
                .cloned()
                .collect();
            let mut failed = BTreeSet::new();
            for machine in scope.unacknowledged(provider, &recipients) {
                let key = (machine.clone(), account.clone(), provider.to_owned());
                if !connected.contains(&machine) {
                    continue;
                }
                if !BACKOFF
                    .lock()
                    .due(&key, status.auth_generation, Instant::now())
                {
                    failed.insert(machine);
                    continue;
                }
                // Records the acknowledgement on success.
                match sync_provider_account_auth_to_machine(
                    &state.accounts,
                    &machine,
                    provider,
                    &account,
                )
                .await
                {
                    Ok(generation) => {
                        BACKOFF.lock().succeeded(&key);
                        let _ = generation;
                    }
                    Err(error) => {
                        tracing::warn!(%error, machine_id = %machine, provider_id = %provider,
                            account = account.as_str(), generation = status.auth_generation,
                            "Provider credential delivery not acknowledged; retrying later");
                        BACKOFF
                            .lock()
                            .failed(key, status.auth_generation, Instant::now());
                        failed.insert(machine);
                    }
                }
            }
            match scope.reconcile_distribution(provider, &recipients, &failed) {
                Ok(Some(marked)) => {
                    tracing::info!(provider_id = %provider, account = account.as_str(),
                    generation = marked.auth_generation, state = ?marked.distribution_state,
                    "Provider credential distribution reconciled")
                }
                Ok(None) => {}
                // Superseded meanwhile: the next pass reconciles the new one.
                Err(error) => {
                    tracing::debug!(%error, provider_id = %provider, "stale distribution reconciliation")
                }
            }
            // Revisit all acknowledged root generations, not just deliveries
            // newly completed this pass. Tail admission can transiently fail,
            // and Undo Trash may make an old failure eligible again.
            if account.is_default()
                && let Some(current) = scope.status(provider)
            {
                let deliveries = scope.deliveries(provider);
                let synchronized_generations = recipients
                    .iter()
                    .filter_map(|(machine, enrollment)| {
                        let delivery = deliveries.get(machine)?;
                        (connected.contains(machine)
                            && &delivery.enrollment == enrollment
                            && delivery.generation == current.auth_generation)
                            .then(|| (machine.clone(), delivery.generation))
                    })
                    .collect();
                let replicas = BTreeMap::from([(
                    provider.to_owned(),
                    ProviderDistributionOutcome {
                        synchronized_generations,
                        ..ProviderDistributionOutcome::default()
                    },
                )]);
                recover_failed_provider_sessions(state, std::slice::from_ref(&current), &replicas)
                    .await;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn key(machine: &str) -> Key {
        (machine.into(), Default::default(), "codex".into())
    }

    fn inventory(
        generation: u64,
        state: crate::machine_protocol::ProviderMaterializationState,
    ) -> crate::machine_protocol::PluginInventory {
        serde_json::from_value(serde_json::json!({
            "plugin_id": "codex", "plugin_version": "1.0.0", "plugin_kind": "agent_provider",
            "generation_digest": "d", "contract_fingerprint": "f", "state": "active",
            "auth_generation": generation, "replica_state": "current", "materialization_state": state,
        }))
        .unwrap()
    }

    #[tokio::test]
    async fn custody_removal_reopens_only_matching_account_delivery() {
        let tmp = tempfile::tempdir().unwrap();
        let root = crate::provider_service::ProviderAuthService::open(tmp.path()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let other = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let provider = "matrix-pi-anthropic";
        let scope = root.account(&account).unwrap();
        let sibling = root.account(&other).unwrap();
        for service in [&scope, &sibling] {
            service
                .record_delivery(provider, ("ovh", "key"), 3)
                .unwrap();
        }
        observe_custody_removal(&root, "ovh", &account, provider, 2, false);
        assert!(scope.deliveries(provider).contains_key("ovh"));
        observe_custody_removal(&root, "ovh", &account, provider, 3, false);
        tokio::time::timeout(Duration::from_secs(5), async {
            while scope.deliveries(provider).contains_key("ovh") {
                tokio::task::yield_now().await;
            }
        })
        .await
        .unwrap();
        assert!(sibling.deliveries(provider).contains_key("ovh"));
        let key = ("ovh".into(), account.clone(), provider.into());
        BACKOFF.lock().failed(key.clone(), 3, Instant::now());
        observe_custody_removal(&root, "ovh", &account, provider, 3, true);
        assert!(BACKOFF.lock().due(&key, 3, Instant::now()));
    }

    #[test]
    fn only_contradicting_evidence_forgets_an_acknowledgement() {
        use crate::machine_protocol::ProviderMaterializationState::{
            Current, Failed, NotInstalled,
        };
        assert!(!contradicts(&inventory(16, NotInstalled), 16));
        assert!(!contradicts(&inventory(17, Current), 16));
        assert!(contradicts(&inventory(16, Failed), 16));
        assert!(contradicts(&inventory(15, Current), 16));
    }

    #[test]
    fn a_failed_recipient_backs_off_until_it_reconnects() {
        let mut backoff = Backoff::default();
        let now = Instant::now();
        assert!(backoff.due(&key("hawk"), 16, now));
        backoff.failed(key("hawk"), 16, now);
        assert!(!backoff.due(&key("hawk"), 16, now));
        assert!(backoff.due(&key("hawk"), 16, now + DELAYS[0]));
        // A newer generation is sent at once; another Machine is unaffected.
        assert!(backoff.due(&key("hawk"), 17, now));
        assert!(backoff.due(&key("ovh"), 16, now));
        // Failures back off further, capped at an hour.
        for _ in 0..10 {
            backoff.failed(key("hawk"), 16, now);
        }
        assert!(!backoff.due(&key("hawk"), 16, now + DELAYS[4]));
        assert!(backoff.due(&key("hawk"), 16, now + DELAYS[5]));
        // A reconnect (by Machine id, whatever its connection) retries at once.
        backoff.reset_machine("hawk");
        assert!(backoff.due(&key("hawk"), 16, now));
        backoff.failed(key("hawk"), 16, now);
        backoff.succeeded(&key("hawk"));
        assert!(backoff.due(&key("hawk"), 16, now));
    }

    #[test]
    fn pending_contradictions_retain_highest_revision() {
        let machine = "test-monotonic-retry-machine";
        let provider = "codex";
        let rev3 = crate::provider_service::ObservedDelivery {
            delivery: crate::provider_service::Delivery {
                generation: 1,
                enrollment: "e1".into(),
            },
            revision: 3,
        };
        let rev5 = crate::provider_service::ObservedDelivery {
            delivery: crate::provider_service::Delivery {
                generation: 2,
                enrollment: "e1".into(),
            },
            revision: 5,
        };
        record_pending_contradiction(machine, provider, &rev5);
        // Delayed older failure must NOT overwrite revision 5.
        record_pending_contradiction(machine, provider, &rev3);
        let key = (machine.to_owned(), provider.to_owned());
        assert_eq!(PENDING_CONTRADICTIONS.lock().get(&key), Some(&rev5));
        // Clearing an older revision must NOT evict revision 5.
        clear_pending_contradiction_up_to(machine, provider, 3);
        assert_eq!(PENDING_CONTRADICTIONS.lock().get(&key), Some(&rev5));
        // Clearing revision 5 removes it cleanly.
        clear_pending_contradiction_up_to(machine, provider, 5);
        assert!(!PENDING_CONTRADICTIONS.lock().contains_key(&key));
    }
}
