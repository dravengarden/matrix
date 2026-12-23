//! Document translation on a named Codex account (req-9d4t6e, req-9d4t6f).
//!
//! The credential lives in the account's Service vault and is replicated to
//! every Machine, so the translation runs the exact Codex release's signed
//! collector (`translate`) on one Machine in the account's replica scope, at
//! the vault's current generation, on a private copy of the sealed credential.
//! The Controller never reads, copies or spawns with a Provider credential.
//!
//! - The account is the owner's choice or, unset, the owner's Codex default
//!   account (`registry.defaults.codex`) at request time; it is never
//!   replaced by another account when unavailable.
//! - The command is enqueued under the owner's account lock after ownership,
//!   the kill switch, revocation, admission revision, identity and the
//!   current vault generation are rechecked
//!   ([`super::usage::portable::under_account_lock`]).
//! - Candidates: connected Machines speaking protocol 75 with an exact active
//!   Codex release that declares a refresh-free translation turn, passing the
//!   serialized account admission and host runtime policy. A pinned Machine
//!   never fails over; automatic placement follows
//!   `doc_translation.machine_order`, then Machine ID, and moves once on a
//!   local, retryable refusal of a turn that certainly did not start.
use super::*;
use crate::machine_protocol::PluginInventory;
use crate::machine_protocol::portable_usage::{
    PORTABLE_TRANSLATION_PROTOCOL_VERSION, PortableTranslationBlock, PortableTranslationRequest,
};
use crate::provider_account::ProviderAccountId;
use crate::usage::portable::TranslationFailure;

/// The only Provider whose subscription account translates.
pub const PROVIDER: &str = "codex";

/// How long a Machine may still start a dispatched batch.
const REQUEST_LIFETIME_MS: i64 = 100_000;

/// Closed degraded reasons of the Codex route.
pub mod degraded {
    pub const SIGN_IN_REQUIRED: &str = "sign_in_required";
    pub const ACCOUNT_UNAVAILABLE: &str = "account_unavailable";
    pub const MACHINE_UPDATE_REQUIRED: &str = "machine_update_required";
    pub const MACHINE_UNAVAILABLE: &str = "machine_unavailable";
    pub const MACHINE_NOT_ALLOWED: &str = "machine_not_allowed";
}

/// The owner's resolved translation account.
#[derive(Clone)]
pub struct Account {
    pub id: ProviderAccountId,
    pub label: String,
    target: super::usage::portable::Target,
    members: Vec<String>,
}

/// A request-time refusal: a closed degraded reason (and the account label
/// when the account itself resolved).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refusal {
    pub code: &'static str,
    pub label: Option<String>,
}

impl Refusal {
    fn new(code: &'static str) -> Self {
        Self { code, label: None }
    }
}

/// Which account an owner's preference selects: an explicit account, or the
/// Codex default account at request time. `None` when there is none.
#[must_use]
pub fn selected_account(
    registry: &crate::store::provider_accounts::Registry,
    preferred: Option<&ProviderAccountId>,
) -> Option<ProviderAccountId> {
    preferred
        .cloned()
        .or_else(|| registry.defaults.get(PROVIDER).cloned())
        .filter(|id| !id.is_default())
}

/// Resolve the owner's translation account to a Ready vault generation.
///
/// # Errors
/// `account_unavailable` (none, another owner's, not Codex, disabled,
/// revoking or blocked) or `sign_in_required` (no Ready credential).
pub async fn resolve(
    state: &AppState,
    owner: &str,
    preferred: Option<&ProviderAccountId>,
) -> Result<Account, Refusal> {
    let store = state
        .store
        .as_ref()
        .ok_or(Refusal::new(degraded::ACCOUNT_UNAVAILABLE))?;
    let registry = store.provider_accounts(owner).await.map_err(|error| {
        tracing::warn!(%error, "translation account registry unavailable");
        Refusal::new(degraded::ACCOUNT_UNAVAILABLE)
    })?;
    let id = selected_account(&registry, preferred)
        .ok_or(Refusal::new(degraded::ACCOUNT_UNAVAILABLE))?;
    // The registry is the caller's own: another owner's account is absent.
    let account = registry
        .accounts
        .iter()
        .find(|account| account.id == id)
        .ok_or(Refusal::new(degraded::ACCOUNT_UNAVAILABLE))?;
    let refused = |code| Refusal {
        code,
        label: Some(account.label.clone()),
    };
    if account.provider_id != PROVIDER || !account.available() {
        return Err(refused(degraded::ACCOUNT_UNAVAILABLE));
    }
    if super::named_only_admitted(state, &account.provider_id, &id)
        .await
        .is_err()
    {
        return Err(refused(degraded::ACCOUNT_UNAVAILABLE));
    }
    let sign_in = store.latest_vault_sign_in(owner, &id).await.map_err(|error| {
        tracing::warn!(%error, account_id = id.as_str(), "translation account sign-in unavailable");
        refused(degraded::ACCOUNT_UNAVAILABLE)
    })?;
    let target = match super::usage::portable::target(state, account, sign_in) {
        Some(Ok(target)) => target,
        Some(Err("portable_credentials_required")) => {
            return Err(refused(degraded::SIGN_IN_REQUIRED));
        }
        // No released collector serves the account here at all.
        Some(Err("account_usage_unsupported")) => {
            return Err(refused(degraded::MACHINE_UPDATE_REQUIRED));
        }
        Some(Err(_)) | None => return Err(refused(degraded::ACCOUNT_UNAVAILABLE)),
    };
    Ok(Account {
        id,
        label: account.label.clone(),
        members: state.provider_catalog.portable_account_scope(PROVIDER),
        target,
    })
}

/// One Machine's eligibility for a translation of the account.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Candidate {
    pub machine_id: String,
    /// Speaks [`PORTABLE_TRANSLATION_PROTOCOL_VERSION`] and holds
    /// account-scope subscription replicas.
    pub current: bool,
    /// The exact active release declares a refresh-free translation turn.
    pub translation: bool,
    /// The Controller's sticky serialized requirements are still advertised.
    pub admission: bool,
    /// Host runtime policy admits Codex requests there.
    pub allowed: bool,
}

impl Candidate {
    fn qualifies(&self) -> bool {
        self.current && self.translation && self.admission && self.allowed
    }

    fn refusal(&self) -> &'static str {
        if self.allowed {
            degraded::MACHINE_UPDATE_REQUIRED
        } else {
            degraded::MACHINE_NOT_ALLOWED
        }
    }
}

/// The Machines a batch may run on, in order (a pinned Machine alone).
///
/// `connected` names every connected Machine; `candidates` those holding an
/// exact active Codex release.
///
/// # Errors
/// The closed reason no Machine qualifies.
pub fn order(
    pinned: Option<&str>,
    machine_order: &[String],
    connected: &[String],
    candidates: &[Candidate],
) -> Result<Vec<String>, &'static str> {
    if let Some(pinned) = pinned {
        if !connected.iter().any(|machine| machine == pinned) {
            return Err(degraded::MACHINE_UNAVAILABLE);
        }
        let Some(candidate) = candidates.iter().find(|c| c.machine_id == pinned) else {
            // Connected without the exact release: an update installs it.
            return Err(degraded::MACHINE_UPDATE_REQUIRED);
        };
        if !candidate.allowed {
            return Err(degraded::MACHINE_NOT_ALLOWED);
        }
        return if candidate.qualifies() {
            Ok(vec![pinned.to_owned()])
        } else {
            Err(candidate.refusal())
        };
    }
    let mut qualifying: Vec<&Candidate> = candidates.iter().filter(|c| c.qualifies()).collect();
    if qualifying.is_empty() {
        if connected.is_empty() {
            return Err(degraded::MACHINE_UNAVAILABLE);
        }
        // Prefer naming an update over host policy when both occur: an
        // update can make a Machine eligible, policy is the owner's choice.
        return Err(
            if candidates.is_empty() || candidates.iter().any(|c| c.allowed) {
                degraded::MACHINE_UPDATE_REQUIRED
            } else {
                degraded::MACHINE_NOT_ALLOWED
            },
        );
    }
    let rank = |machine: &str| {
        machine_order
            .iter()
            .position(|preferred| preferred == machine)
            .unwrap_or(usize::MAX)
    };
    qualifying.sort_by(|left, right| {
        rank(&left.machine_id)
            .cmp(&rank(&right.machine_id))
            .then(left.machine_id.cmp(&right.machine_id))
    });
    Ok(qualifying
        .into_iter()
        .map(|c| c.machine_id.clone())
        .collect())
}

/// Whether automatic placement moves a batch to its next Machine: the turn
/// certainly did not start, and the refusal is local and retryable, never an
/// authentication failure. A turn that may have run is never run again.
#[must_use]
pub fn fails_over(failure: TranslationFailure) -> bool {
    !failure.started
        && matches!(
            failure.code,
            "portable_usage_machine_unavailable"
                | "machine_connection_changed"
                | "account_busy"
                | "portable_usage_busy"
                | "portable_usage_replica_pending"
        )
}

/// The account's candidates on every connected Machine.
fn candidates(
    state: &AppState,
    account: &Account,
) -> (Vec<String>, Vec<(Candidate, PluginInventory)>) {
    let connected = state.machine_control.connected_machine_ids();
    let Some(host) = state
        .usage
        .portable_usage_host(&account.members)
        .filter(|host| host.plugin_id == account.target.plugin_id)
    else {
        return (connected, Vec::new());
    };
    let candidates = host
        .candidates
        .into_iter()
        .map(|(machine, plugin, _)| {
            (
                Candidate {
                    current: state
                        .machine_control
                        .machine_supports(&machine, PORTABLE_TRANSLATION_PROTOCOL_VERSION)
                        && super::portable::machine_ready(state, &machine, PROVIDER),
                    translation: state.usage.refresh_free_translation(&plugin),
                    admission: state
                        .machine_control
                        .check_account_admission(&machine, &plugin.plugin_id, &account.id)
                        .is_ok(),
                    allowed: state.supervisor.vendor_request_allowed(PROVIDER, &machine),
                    machine_id: machine,
                },
                plugin,
            )
        })
        .collect();
    (connected, candidates)
}

/// The Machines (with their exact Codex release) a batch may run on.
///
/// # Errors
/// The closed reason no Machine qualifies.
pub fn placement(
    state: &AppState,
    account: &Account,
    pinned: Option<&str>,
) -> Result<Vec<(String, PluginInventory)>, &'static str> {
    let (connected, found) = candidates(state, account);
    let machine_order = state
        .service_config
        .get(&crate::config::schema::DOC_TRANSLATION_MACHINE_ORDER);
    let plain: Vec<Candidate> = found.iter().map(|(c, _)| c.clone()).collect();
    let ordered = order(pinned, &machine_order, &connected, &plain)?;
    Ok(ordered
        .into_iter()
        .filter_map(|machine| {
            found
                .iter()
                .find(|(candidate, _)| candidate.machine_id == machine)
                .map(|(_, plugin)| (machine, plugin.clone()))
        })
        .collect())
}

/// One batch's route parameters.
pub struct Batch<'a> {
    pub model: &'a str,
    pub effort: &'a str,
    pub target_lang: &'a str,
    pub prompt_version: &'a str,
    pub blocks: Vec<PortableTranslationBlock>,
}

/// Translate one batch on `machine` under the account lock. The reply is
/// untrusted input to the Controller's validator.
///
/// # Errors
/// A closed refusal code, and whether the turn may have run.
pub async fn translate_on(
    state: &AppState,
    owner: &str,
    account: &Account,
    (machine, plugin): (&str, &PluginInventory),
    batch: &Batch<'_>,
) -> Result<serde_json::Value, TranslationFailure> {
    let request = PortableTranslationRequest {
        account_id: account.id.clone(),
        plugin_id: plugin.plugin_id.clone(),
        plugin_version: plugin.plugin_version.clone(),
        generation_digest: plugin.generation_digest.clone(),
        auth_generation: account.target.auth_generation,
        model: batch.model.to_owned(),
        effort: batch.effort.to_owned(),
        target_lang: batch.target_lang.to_owned(),
        prompt_version: batch.prompt_version.to_owned(),
        blocks: batch.blocks.clone(),
        expires_at_ms: now_ms().saturating_add(REQUEST_LIFETIME_MS),
    };
    let (pending, code) = super::usage::portable::under_account_lock(
        state,
        owner,
        &account.id,
        &account.target,
        || {
            crate::usage::portable::begin_translate(
                &state.machine_control,
                machine,
                plugin,
                request,
            )
        },
    )
    .await;
    let result = pending.ok_or(TranslationFailure::unsent(code))?.await;
    tracing::info!(account_id = account.id.as_str(), %machine,
        outcome = result.as_ref().err().map_or("translated", |failure| failure.code),
        started = result.as_ref().err().is_none_or(|failure| failure.started),
        "document translation batch settled");
    result
}

/// The closed degraded reason of a final refusal code, if it is one.
#[must_use]
pub fn degraded_reason(code: &str) -> Option<&'static str> {
    Some(match code {
        "portable_usage_authentication_required" | "portable_credentials_required" => {
            degraded::SIGN_IN_REQUIRED
        }
        "account_blocked"
        | "account_binding_changed"
        | "account_disabled"
        | "account_unavailable"
        | "portable_usage_account_required"
        | "antigravity_account_blocked"
        | "antigravity_account_not_admitted"
        | "unavailable" => degraded::ACCOUNT_UNAVAILABLE,
        "portable_usage_machine_unavailable" | "machine_connection_changed" => {
            degraded::MACHINE_UNAVAILABLE
        }
        "machine_usage_update_required"
        | "broker_capability_missing"
        | "portable_translation_unsupported"
        | "portable_usage_collector_unavailable"
        | "portable_usage_refresh_unsupported" => degraded::MACHINE_UPDATE_REQUIRED,
        "runtime_not_allowed" => degraded::MACHINE_NOT_ALLOWED,
        _ => return None,
    })
}

/// A short reader-facing reason for a refusal that is not degraded.
#[must_use]
pub fn failure_text(code: &str) -> &'static str {
    match code {
        "account_busy" | "portable_usage_busy" => "the account is busy on the Machine",
        "portable_usage_replica_pending" => "the account's credential is still being delivered",
        "portable_usage_throttled" => "the Provider is rate limiting this account",
        "portable_usage_temporarily_unavailable" => "the Machine did not answer in time",
        "portable_translation_cancelled" => "the account was signed out or stopped",
        "machine_usage_busy" => "the Machine is busy",
        _ => "the translation turn failed",
    }
}

/// Every owned Codex account (ID and label) for the Settings choice.
///
/// # Errors
/// `unavailable` without a store.
pub async fn choices(
    state: &AppState,
    owner: &str,
) -> Result<(Vec<serde_json::Value>, Option<String>), &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store.provider_accounts(owner).await.map_err(|error| {
        tracing::warn!(%error, "translation account registry unavailable");
        "unavailable"
    })?;
    let default = selected_account(&registry, None);
    let accounts = registry
        .accounts
        .iter()
        .filter(|account| account.provider_id == PROVIDER && !account.id.is_default())
        .map(|account| {
            serde_json::json!({"id": account.id, "label": account.label,
                "available": account.available(), "default": Some(&account.id) == default.as_ref()})
        })
        .collect();
    let default_label = default.and_then(|id| {
        registry
            .accounts
            .iter()
            .find(|account| account.id == id)
            .map(|account| account.label.clone())
    });
    Ok((accounts, default_label))
}

/// Whether `id` is an available (enabled, not revoking) Codex account `owner`
/// owns: removed, disabled or revoking accounts are not accepted for a new
/// preference.
///
/// # Errors
/// `unavailable` without a store.
pub async fn owns_codex_account(
    state: &AppState,
    owner: &str,
    id: &ProviderAccountId,
) -> Result<bool, &'static str> {
    let store = state.store.as_ref().ok_or("unavailable")?;
    let registry = store.provider_accounts(owner).await.map_err(|error| {
        tracing::warn!(%error, "translation account registry unavailable");
        "unavailable"
    })?;
    Ok(registry.accounts.iter().any(|account| {
        &account.id == id
            && account.provider_id == PROVIDER
            && account.available()
            && !id.is_default()
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A changed digest is a changed answer.
    #[test]
    fn random_candidates_are_ordered_as_recorded() {
        const MACHINES: [&str; 4] = ["falcon", "hawk", "ovh", "sparrow"];
        let mut rng = super::super::usage::native_target_tests::Rng(52);
        let mut digest = sha2::Sha256::new();
        for _ in 0..200_000 {
            let mut some = |of: u64| {
                let chosen = MACHINES.into_iter().filter(|_| rng.below(of) > 0);
                chosen.map(str::to_owned).collect::<Vec<_>>()
            };
            let (connected, preferred) = (some(4), some(2));
            let candidates: Vec<_> = some(4)
                .into_iter()
                .map(|machine_id| Candidate {
                    machine_id,
                    current: rng.below(4) > 0,
                    translation: rng.below(4) > 0,
                    admission: rng.below(4) > 0,
                    allowed: rng.below(2) > 0,
                })
                .collect();
            let pinned =
                (rng.below(3) == 0).then(|| MACHINES[usize::try_from(rng.below(4)).unwrap()]);
            let ordered = order(pinned, &preferred, &connected, &candidates);
            digest.update(format!("{ordered:?}\n"));
        }
        assert_eq!(
            format!("{:x}", digest.finalize()),
            "34505b4e45713df577b3840f702c5e62b70a055c8ae49334fde05af1616a3dad"
        );
    }

    fn candidate(machine: &str) -> Candidate {
        Candidate {
            machine_id: machine.into(),
            current: true,
            translation: true,
            admission: true,
            allowed: true,
        }
    }

    fn ids(list: &[&str]) -> Vec<String> {
        list.iter().map(|id| (*id).to_owned()).collect()
    }

    #[test]
    fn the_default_account_follows_the_codex_default_at_request_time() {
        let mut registry: crate::store::provider_accounts::Registry =
            serde_json::from_value(serde_json::json!({
                "revision": 3, "accounts": [], "defaults": {
                    "codex": "11111111-1111-4111-8111-111111111111"}
            }))
            .unwrap();
        assert_eq!(
            selected_account(&registry, None).unwrap().as_str(),
            "11111111-1111-4111-8111-111111111111"
        );
        // An explicit choice wins and never falls back to the default.
        let explicit: ProviderAccountId = "22222222-2222-4222-8222-222222222222".parse().unwrap();
        assert_eq!(
            selected_account(&registry, Some(&explicit)),
            Some(explicit.clone())
        );
        // Changing the default changes the next request's account.
        registry.defaults.insert(PROVIDER.into(), explicit.clone());
        assert_eq!(selected_account(&registry, None), Some(explicit));
        registry.defaults.clear();
        assert_eq!(selected_account(&registry, None), None);
        // The legacy default account never translates.
        assert_eq!(
            selected_account(&registry, Some(&ProviderAccountId::default())),
            None
        );
    }

    #[test]
    fn automatic_placement_follows_the_service_order_then_the_machine_id() {
        let connected = ids(&["falcon", "hawk", "ovh"]);
        let all = [candidate("hawk"), candidate("ovh"), candidate("falcon")];
        assert_eq!(
            order(None, &ids(&["ovh"]), &connected, &all).unwrap(),
            ids(&["ovh", "falcon", "hawk"])
        );
        assert_eq!(
            order(None, &[], &connected, &all).unwrap(),
            ids(&["falcon", "hawk", "ovh"])
        );
    }

    #[test]
    fn host_policy_and_updates_filter_automatic_candidates() {
        let connected = ids(&["hawk", "ovh"]);
        let mut forbidden = candidate("ovh");
        forbidden.allowed = false;
        let mut outdated = candidate("hawk");
        outdated.current = false;
        assert_eq!(
            order(
                None,
                &ids(&["ovh"]),
                &connected,
                &[forbidden.clone(), candidate("hawk")]
            )
            .unwrap(),
            ids(&["hawk"])
        );
        assert_eq!(
            order(
                None,
                &[],
                &connected,
                &[forbidden.clone(), outdated.clone()]
            ),
            Err(degraded::MACHINE_UPDATE_REQUIRED)
        );
        assert_eq!(
            order(None, &[], &connected, &[forbidden]),
            Err(degraded::MACHINE_NOT_ALLOWED)
        );
        let mut undeclared = candidate("hawk");
        undeclared.translation = false;
        assert_eq!(
            order(None, &[], &connected, &[undeclared]),
            Err(degraded::MACHINE_UPDATE_REQUIRED)
        );
        assert_eq!(
            order(None, &[], &[], &[]),
            Err(degraded::MACHINE_UNAVAILABLE)
        );
        assert_eq!(
            order(None, &[], &connected, &[]),
            Err(degraded::MACHINE_UPDATE_REQUIRED)
        );
    }

    #[test]
    fn a_pinned_machine_never_fails_over_and_names_its_refusal() {
        let connected = ids(&["hawk", "ovh"]);
        let all = [candidate("hawk"), candidate("ovh")];
        assert_eq!(
            order(Some("hawk"), &ids(&["ovh"]), &connected, &all).unwrap(),
            ids(&["hawk"])
        );
        assert_eq!(
            order(Some("falcon"), &[], &connected, &all),
            Err(degraded::MACHINE_UNAVAILABLE)
        );
        // Connected but without the exact release, or below protocol 75.
        assert_eq!(
            order(Some("hawk"), &[], &connected, &[candidate("ovh")]),
            Err(degraded::MACHINE_UPDATE_REQUIRED)
        );
        let mut outdated = candidate("hawk");
        outdated.current = false;
        assert_eq!(
            order(Some("hawk"), &[], &connected, &[outdated, candidate("ovh")]),
            Err(degraded::MACHINE_UPDATE_REQUIRED)
        );
        let mut forbidden = candidate("hawk");
        forbidden.allowed = false;
        assert_eq!(
            order(
                Some("hawk"),
                &[],
                &connected,
                &[forbidden, candidate("ovh")]
            ),
            Err(degraded::MACHINE_NOT_ALLOWED)
        );
    }

    #[test]
    fn only_local_retryable_refusals_fail_over_and_authentication_degrades() {
        for code in [
            "portable_usage_machine_unavailable",
            "account_busy",
            "portable_usage_busy",
            "portable_usage_replica_pending",
        ] {
            assert!(fails_over(TranslationFailure::unsent(code)), "{code}");
            // The same refusal after the turn may have run ends the batch.
            let started = true;
            assert!(!fails_over(TranslationFailure { started, code }), "{code}");
        }
        for code in [
            "portable_usage_authentication_required",
            "portable_translation_failed",
            "portable_translation_cancelled",
            "runtime_not_allowed",
            "account_blocked",
        ] {
            assert!(!fails_over(TranslationFailure::unsent(code)), "{code}");
        }
        assert_eq!(
            degraded_reason("portable_usage_authentication_required"),
            Some(degraded::SIGN_IN_REQUIRED)
        );
        assert_eq!(
            degraded_reason("account_blocked"),
            Some(degraded::ACCOUNT_UNAVAILABLE)
        );
        assert_eq!(
            degraded_reason("account_binding_changed"),
            Some(degraded::ACCOUNT_UNAVAILABLE)
        );
        assert_eq!(
            degraded_reason("machine_usage_update_required"),
            Some(degraded::MACHINE_UPDATE_REQUIRED)
        );
        assert_eq!(
            degraded_reason("runtime_not_allowed"),
            Some(degraded::MACHINE_NOT_ALLOWED)
        );
        assert_eq!(degraded_reason("portable_translation_failed"), None);
        assert_ne!(failure_text("account_busy"), failure_text("unknown"));
    }
}
