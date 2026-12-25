//! Controller runtime for Cowboy Automations (`docs/automations.md`).
//!
//! Coordinates live Service `[automations]` guardrails, owner reauthorization,
//! server-side Machine/workspace/Provider placement resolution, colocated
//! `trusted_unattended` admission, the O(1) background scheduler, authenticated
//! HTTP routes, and Web Push v2 delivery.

pub mod api;
pub mod auth;
mod effects;
pub mod engine;
pub mod ledger;
mod placement;
#[cfg(test)]
pub(super) mod placement_tests;
mod push;
#[cfg(test)]
pub(super) mod tests;

use std::sync::{Arc, OnceLock};
use std::time::Duration;

use tokio::sync::Notify;

use super::AppState;
use super::home_admission_http::HomeAdmissionHttpService;
use crate::automations::ResolvedPlacementV1;
use crate::automations::spec::{AutomationSpecV1, ValidationPolicy};
use crate::config::schema::{
    AUTOMATIONS_DEFAULT_TIMEOUT, AUTOMATIONS_ENABLED, AUTOMATIONS_MANUAL_RUN_MIN_INTERVAL,
    AUTOMATIONS_MAX_CONCURRENT_PER_ACCOUNT, AUTOMATIONS_MAX_CONCURRENT_RUNS,
    AUTOMATIONS_MAX_CONSECUTIVE_FAILURES, AUTOMATIONS_MAX_PENDING_REVISIONS,
    AUTOMATIONS_MAX_PER_OWNER, AUTOMATIONS_MAX_REVISION_STORAGE_BYTES, AUTOMATIONS_MAX_TIMEOUT,
    AUTOMATIONS_MIN_INTERVAL,
};
use crate::store::automations::{AdmissionLimits, TriageRunItem};

/// The Home Pack component that runs the automation Pack.
pub const COMPONENT: &str = "automation";

#[derive(Debug, Clone)]
struct RetryBackoffEntry {
    machine_id: String,
    next_retry_ms: i64,
    attempts: u32,
}

/// Process-local wake handle, stop broadcaster, active run tracker, and bounded
/// reconcile backoff state for the Automations scheduler loop.
#[derive(Clone, Default)]
pub struct Coordinator {
    pub wake: Arc<Notify>,
    pub stop_wake: Arc<Notify>,
    pub in_flight_runs: Arc<parking_lot::Mutex<std::collections::HashSet<String>>>,
    retry_backoff: Arc<parking_lot::Mutex<std::collections::HashMap<String, RetryBackoffEntry>>>,
    /// Set at startup if the Home runs the Pack. An error if it could not open,
    /// with the reason if the owner can act on it.
    ledger: Arc<OnceLock<Result<ledger::Ledger, Option<ledger::NotMoved>>>>,
    /// Prepared runs that wait for their turn to send a prompt.
    launches: Arc<parking_lot::Mutex<std::collections::HashMap<String, engine::launch::Start>>>,
}

/// Offer Automations if `home` runs the Pack. Returns the effects it may ask
/// for. Without the Pack there are none, and nothing else changes.
pub async fn install(
    state: &Arc<AppState>,
    home: &Arc<HomeAdmissionHttpService>,
) -> crate::actor_runtime::EffectHandlers {
    let Some(store) = state.store.clone() else {
        return Default::default();
    };
    if !home.runs_component(COMPONENT).await {
        return Default::default();
    }
    let opened = ledger::Ledger::open(home, store.clone()).await;
    let ledger = opened.map_err(|error| {
        tracing::error!(%error, "Automations could not be opened");
        let reason = error.downcast_ref().copied();
        // Nobody can say which Agents the automations use.
        store.set_agent_use(Arc::new(move |_, _| {
            Box::pin(async move { Err(unavailable(reason)) })
        }));
        reason
    });
    let open = ledger.is_ok();
    let _ = state.automations.ledger.set(ledger);
    state.automations.wake();
    if open {
        tokio::spawn(push::tell_of_restore(Arc::clone(state)));
    }
    effects::handlers(state)
}

fn unavailable(reason: Option<ledger::NotMoved>) -> anyhow::Error {
    reason.map_or_else(|| anyhow::anyhow!("automations_unavailable"), Into::into)
}

impl Coordinator {
    /// Why automations are off, if the owner has to repair something.
    #[must_use]
    pub fn not_moved(&self) -> Option<ledger::NotMoved> {
        self.ledger.get()?.as_ref().err().copied().flatten()
    }

    #[must_use]
    pub fn ledger(&self) -> Option<&ledger::Ledger> {
        self.ledger.get()?.as_ref().ok()
    }

    /// An owner's automations as clients see them. A host without Automations
    /// has none.
    pub async fn rows(
        &self,
        owner: &str,
        include_archived: bool,
    ) -> anyhow::Result<Vec<serde_json::Value>> {
        let Some(ledger) = self.ledger_or_none()? else {
            return Ok(vec![]);
        };
        let found = ledger.list_automations(owner, include_archived).await?;
        Ok(api::agent_binding::list_rows(ledger, owner, found).await)
    }

    pub async fn triage(
        &self,
        owner: &str,
        unread_only: bool,
        limit: i64,
    ) -> anyhow::Result<Vec<TriageRunItem>> {
        let Some(ledger) = self.ledger_or_none()? else {
            return Ok(vec![]);
        };
        ledger
            .list_automation_triage_runs(owner, unread_only, limit)
            .await
    }

    /// None if the host does not offer Automations, an error if it should.
    pub fn ledger_or_none(&self) -> anyhow::Result<Option<&ledger::Ledger>> {
        match self.ledger.get() {
            Some(Err(reason)) => Err(unavailable(*reason)),
            Some(Ok(ledger)) => Ok(Some(ledger)),
            None => Ok(None),
        }
    }

    pub fn wake(&self) {
        self.wake.notify_one();
    }

    /// Wake both the scheduler loop and every active turn observer so stop /
    /// pause / archive requests interrupt busy runs immediately.
    pub fn notify_stop(&self) {
        self.stop_wake.notify_waiters();
        self.wake.notify_one();
    }

    /// Clear any offline/retry backoff entries waiting on `machine_id` and wake
    /// the scheduler so pending stop fences and settling runs reconcile immediately.
    pub fn on_machine_connected(&self, machine_id: &str) {
        let mut map = self.retry_backoff.lock();
        map.retain(|_, entry| entry.machine_id != machine_id);
        drop(map);
        self.wake.notify_one();
    }

    #[must_use]
    pub fn is_backed_off(&self, key: &str, now_ms: i64) -> bool {
        self.retry_backoff
            .lock()
            .get(key)
            .is_some_and(|entry| entry.next_retry_ms > now_ms)
    }

    pub fn record_backoff(&self, key: &str, machine_id: &str, now_ms: i64) -> i64 {
        let mut map = self.retry_backoff.lock();
        let attempts = map.get(key).map_or(0, |entry| entry.attempts) + 1;
        let delay_ms = match attempts {
            1 => 2_000,
            2 => 5_000,
            3 => 15_000,
            _ => 30_000,
        };
        let next_retry_ms = now_ms.saturating_add(delay_ms);
        map.insert(
            key.to_owned(),
            RetryBackoffEntry {
                machine_id: machine_id.to_owned(),
                next_retry_ms,
                attempts,
            },
        );
        next_retry_ms
    }

    pub fn clear_backoff(&self, key: &str) {
        self.retry_backoff.lock().remove(key);
    }

    /// Prune expired backoff entries that were eligible at or before
    /// `prune_before_ms` and return the earliest remaining retry timestamp.
    #[must_use]
    pub fn earliest_retry_ms(&self, prune_before_ms: i64) -> Option<i64> {
        let mut map = self.retry_backoff.lock();
        map.retain(|_, entry| entry.next_retry_ms > prune_before_ms);
        map.values().map(|entry| entry.next_retry_ms).min()
    }

    pub fn try_claim_observer(&self, run_id: &str) -> bool {
        self.in_flight_runs.lock().insert(run_id.to_owned())
    }

    pub fn release_observer(&self, run_id: &str) {
        self.in_flight_runs.lock().remove(run_id);
    }

    #[must_use]
    pub fn has_observer(&self, run_id: &str) -> bool {
        self.in_flight_runs.lock().contains(run_id)
    }
}

/// Live Service `[automations]` guardrails resolved from `cowboy-service.toml`.
#[derive(Debug, Clone, Copy)]
pub struct ServicePolicy {
    pub enabled: bool,
    pub min_interval_ms: i64,
    pub manual_run_min_interval_ms: i64,
    pub max_automations_per_owner: i64,
    pub max_concurrent_runs: i64,
    pub max_concurrent_per_account: i64,
    pub default_timeout_ms: i64,
    pub max_timeout_ms: i64,
    pub max_consecutive_failures: i64,
    pub max_pending_revisions_per_automation: i64,
    pub max_revision_storage_bytes_per_owner: i64,
}

impl ServicePolicy {
    #[must_use]
    pub fn from_state(state: &AppState) -> Self {
        let cfg = &state.service_config;
        let max_timeout = cfg.get(&AUTOMATIONS_MAX_TIMEOUT);
        let default_timeout = cfg.get(&AUTOMATIONS_DEFAULT_TIMEOUT).min(max_timeout);
        Self {
            enabled: cfg.get(&AUTOMATIONS_ENABLED),
            min_interval_ms: dur_ms(cfg.get(&AUTOMATIONS_MIN_INTERVAL)),
            manual_run_min_interval_ms: dur_ms(cfg.get(&AUTOMATIONS_MANUAL_RUN_MIN_INTERVAL)),
            max_automations_per_owner: cfg.get(&AUTOMATIONS_MAX_PER_OWNER),
            max_concurrent_runs: cfg.get(&AUTOMATIONS_MAX_CONCURRENT_RUNS),
            max_concurrent_per_account: cfg.get(&AUTOMATIONS_MAX_CONCURRENT_PER_ACCOUNT),
            default_timeout_ms: dur_ms(default_timeout),
            max_timeout_ms: dur_ms(max_timeout),
            max_consecutive_failures: cfg.get(&AUTOMATIONS_MAX_CONSECUTIVE_FAILURES),
            max_pending_revisions_per_automation: cfg.get(&AUTOMATIONS_MAX_PENDING_REVISIONS),
            max_revision_storage_bytes_per_owner: i64::try_from(
                cfg.get(&AUTOMATIONS_MAX_REVISION_STORAGE_BYTES),
            )
            .unwrap_or(i64::MAX),
        }
    }

    #[must_use]
    pub const fn validation_policy(&self) -> ValidationPolicy {
        ValidationPolicy {
            min_interval_ms: self.min_interval_ms,
            max_timeout_ms: self.max_timeout_ms,
            allow_future_profiles: false,
        }
    }

    #[must_use]
    pub const fn admission_limits(&self) -> AdmissionLimits {
        AdmissionLimits {
            max_concurrent_runs: self.max_concurrent_runs,
            max_concurrent_per_account: self.max_concurrent_per_account,
            manual_run_min_interval_ms: self.manual_run_min_interval_ms,
        }
    }
}

fn dur_ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

#[must_use]
pub fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// True when either the execution or runtime Machine shares the Controller's
/// OS trust boundary (`local` or listed in `--colocated-machine`).
#[must_use]
pub fn is_colocated_placement(
    state: &AppState,
    execution_machine_id: &str,
    runtime_machine_id: &str,
) -> bool {
    execution_machine_id == "local"
        || runtime_machine_id == "local"
        || state.colocated_machines.contains(execution_machine_id)
        || state.colocated_machines.contains(runtime_machine_id)
}

/// Enforce the `trusted_unattended` colocation boundary (`docs/automations.md` §4.1).
pub fn check_trusted_unattended_placement(
    state: &AppState,
    execution_machine_id: &str,
    runtime_machine_id: &str,
) -> Result<(), &'static str> {
    if is_colocated_placement(state, execution_machine_id, runtime_machine_id)
        && !state.allow_colocated_trusted_unattended
    {
        return Err("colocated_trusted_unattended_refused");
    }
    Ok(())
}

/// Fail-closed coordinator gate for `automation_run` sessions (including
/// malformed records claiming `phase == "automation_run"`): blocks workspace
/// MCP relay (`Action::Mcp`) and direct `calls.*`; allows only Agent API calls.
#[must_use]
pub fn coordinator_action_allowed(
    meta: &crate::core::SessionMeta,
    action: &crate::managed_calls::protocol::Action,
) -> bool {
    let Some(binding) = meta.execution_binding.as_ref().filter(|b| {
        b.record().get("phase").and_then(serde_json::Value::as_str)
            == Some(crate::execution_environment::AUTOMATION_RUN_BINDING_PHASE)
    }) else {
        return true;
    };
    binding
        .automation_run()
        .is_some_and(|r| r.validate().is_ok())
        && matches!(
            action,
            crate::managed_calls::protocol::Action::AgentStatus {}
                | crate::managed_calls::protocol::Action::AgentRead { .. }
                | crate::managed_calls::protocol::Action::AgentInvoke { .. }
        )
}

/// Phase 1A defers split execution/runtime Machine placement until multi-Machine
/// staging and transport are specified. Every staging, approval, and launch gate
/// rejects split placement fail-closed.
pub(crate) fn validate_phase_1a_placement(
    execution_machine_id: &str,
    runtime_machine_id: &str,
) -> Result<(), (&'static str, String)> {
    if runtime_machine_id != execution_machine_id {
        return Err((
            "split_runtime_unavailable_in_phase_1a",
            format!(
                "Split runtime/execution placement (`{runtime_machine_id}` != `{execution_machine_id}`) is deferred past Phase 1A; omit `runtime_machine_id` or match `target.machine`"
            ),
        ));
    }
    Ok(())
}

/// Resolve an Automation's authoritative execution/runtime Machines, cryptographic
/// enrollment fingerprints, enrolled workspace path, and exact unattended-eligible
/// Provider (`codex` or `claude-code`, never `antigravity` or unresolved `auto`)
/// strictly from server-owned state (`docs/automations.md` §2.2, §4.1).
pub async fn resolve_authoritative_placement(
    state: &AppState,
    owner_user_id: &str,
    spec: &AutomationSpecV1,
    requested_runtime_machine_id: Option<&str>,
) -> Result<ResolvedPlacementV1, (&'static str, String)> {
    let Some(store) = state.store.as_ref() else {
        return Err(("store_unavailable", "Store unavailable".into()));
    };
    let machines = store
        .list_machines()
        .await
        .map_err(|e| ("store_unavailable", e.to_string()))?;

    let exec_machine = placement::execution_machine(&machines, spec)?;
    let exec_id = exec_machine.id.clone();
    let exec_fp = auth::machine_fingerprint(state, &exec_id)
        .await
        .map_err(|code| {
            (
                code,
                format!("Execution Machine `{exec_id}` failed key verification ({code})"),
            )
        })?;

    let runtime_machine =
        placement::runtime_machine(&machines, &exec_id, requested_runtime_machine_id)?;
    let runtime_id = runtime_machine.id.clone();
    let runtime_fp = auth::machine_fingerprint(state, &runtime_id)
        .await
        .map_err(|code| {
            (
                code,
                format!("Runtime Machine `{runtime_id}` failed key verification ({code})"),
            )
        })?;

    let placement::Target {
        workspace_id,
        workspace_canonical_path,
        provider_id,
    } = placement::target(spec, exec_machine, runtime_machine, || {
        check_trusted_unattended_placement(state, &exec_id, &runtime_id)
    })?;

    // Verify pinned provider account belongs to owner and is available if specified.
    let provider_account_id = if let Some(acct) = spec
        .agent
        .account
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
    {
        let registry = store
            .provider_accounts(owner_user_id)
            .await
            .map_err(|e| ("store_unavailable", e.to_string()))?;
        let ok = registry
            .accounts
            .iter()
            .any(|a| a.id.as_str() == acct && a.available());
        if !ok {
            return Err((
                "pinned_provider_account_unavailable",
                format!("Pinned Provider account `{acct}` is unavailable for owner"),
            ));
        }
        Some(acct.to_owned())
    } else {
        None
    };

    Ok(ResolvedPlacementV1 {
        execution_machine_id: exec_id,
        execution_machine_fingerprint: exec_fp,
        runtime_machine_id: runtime_id,
        runtime_machine_fingerprint: runtime_fp,
        workspace_id,
        workspace_canonical_path,
        provider_id,
        provider_account_id,
        pinned_runtime_id: spec
            .preflight
            .as_ref()
            .filter(|p| p.enabled)
            .map(|p| p.runtime.clone()),
        pinned_exec_sha256: None,
    })
}

/// Owner-scoped live WebSocket broadcast when a run is marked seen.
pub fn broadcast_run_seen(
    state: &AppState,
    owner_user_id: &str,
    automation_id: &str,
    run_id: &str,
    seen_at_ms: i64,
) {
    state
        .hub
        .announce_automation_run_seen(owner_user_id, automation_id, run_id, seen_at_ms);
}
