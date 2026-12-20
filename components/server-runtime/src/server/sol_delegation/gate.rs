//! Cost and concurrency admission for surviving legacy Sol contexts only.
//! The durable Agent API operation is admitted before any of these gates.
use super::{AppState, SessionMeta};
use crate::config::schema::{
    DELEGATION_CODEX_MIN_REMAINING_PERCENT, DELEGATION_SOL_MAX_ACTIVE_PER_PARENT,
};
use crate::core::Hub;
use crate::core::settings_keys::DELEGATION_TASK_PREFIX;
use crate::provider_account::ProviderAccountId;
use crate::store::eval_facts::capture::{
    self,
    observations::{Delegation, SessionContext},
};
use serde::Serialize;
use serde_json::{Value, json};
use std::sync::Arc;

mod quota;
mod refusals;
mod slots;

pub(super) use refusals::paused;
pub(in crate::server) use refusals::record_refusal;
pub use slots::Reservation;
pub(in crate::server) use slots::{
    ensure_recovered, register, register_recovered, release_recovered,
};

const QUOTA: &str = "codex_quota_unavailable";
const PAUSED: &str = "sol_delegation_paused";
const BUSY: &str = "sol_executors_busy";

#[derive(Default)]
pub(in crate::server) struct State {
    quota: quota::Cache,
    slots: slots::Slots,
    refusals: tokio::sync::Mutex<()>,
}

/// The last resolved account's availability, with session-specific pause and
/// slot overlays in status()/view(). A parent's pause must not affect another
/// parent using the same owner's account.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct GateSnapshot {
    pub available: bool,
    pub reason: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub remaining_percent: Option<f64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub paused_until_ms: Option<i64>,
}

impl GateSnapshot {
    fn new(available: bool, reason: &'static str, remaining_percent: Option<f64>) -> Self {
        Self {
            available,
            reason,
            remaining_percent,
            paused_until_ms: None,
        }
    }
}

fn sol_context(parent: &SessionMeta) -> SessionContext {
    SessionContext::from_meta(parent).target_provider("codex")
}

fn capture_refusal(
    parent: &SessionMeta,
    preset: Option<&str>,
    code: &str,
    task: Option<(&str, &str)>,
    at: i64,
) {
    if capture::enabled()
        && let Some(observation) = (Delegation {
            preset,
            error_code: Some(code),
            state: Some("refused"),
            ..Delegation::default()
        })
        .observe("refused", task.as_ref(), at, sol_context(parent))
    {
        observation.emit();
    }
}

fn reject(parent: &SessionMeta, preset: Option<&str>, code: &'static str, reason: &str) -> Value {
    capture_refusal(parent, preset, code, None, crate::usage::now_ms());
    tracing::info!(
        event_name = signal_codes::SignalCode::CowboyDelegationRefused.as_str(),
        code,
        "delegation refused"
    );
    json!({"status":"rejected","error":code,"reason":reason})
}

fn pause_refusal(parent: &SessionMeta, preset: Option<&str>) -> Value {
    reject(
        parent,
        preset,
        PAUSED,
        "Policy delegation is paused after repeated provider refusals.",
    )
}

fn max_active(state: &AppState) -> usize {
    usize::try_from(
        state
            .service_config
            .get(&DELEGATION_SOL_MAX_ACTIVE_PER_PARENT),
    )
    .expect("validated Service setting")
}

/// Only a native context with surviving legacy state still has this gate.
/// A pause, model switch or unresolved off claim cannot remove that state.
fn applies(state: &AppState, parent: &SessionMeta, provider: &str) -> bool {
    provider == "codex" && super::has_legacy_context(&state.hub, &parent.id)
}

/// Reserve before awaiting account/runtime placement or quota I/O. The
/// returned slot is owned by the admitted operation, not by its observer.
pub async fn reserve(
    state: &AppState,
    parent: &SessionMeta,
    provider: &str,
    preset: &str,
) -> Result<Option<Reservation>, Value> {
    let Some(meta) = state.hub.session_info(&parent.id).map(|info| info.meta) else {
        return Ok(None); // The creation handler rechecks caller authority.
    };
    if meta.owner_user_id != parent.owner_user_id || !applies(state, &meta, provider) {
        return Ok(None);
    }
    if paused(state, &meta) {
        return Err(pause_refusal(&meta, Some(preset)));
    }
    ensure_recovered(state).await.map_err(|_| {
        reject(
            &meta,
            Some(preset),
            BUSY,
            "Previous executor watches could not yet be reconciled.",
        )
    })?;
    let _refusals = state.sol_delegation_gate.refusals.lock().await;
    if !applies(state, &meta, provider) {
        return Ok(None); // A context boundary retired this gate while recovering.
    }
    if paused(state, &meta) {
        return Err(pause_refusal(&meta, Some(preset)));
    }
    slots::reserve(state, &meta, preset).map(Some)
}

/// Recheck quota and pause only for a reserved legacy delegation. The
/// retired owner_requested wire field no longer bypasses either check.
pub async fn check_quota(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    owner: &str,
    account: &ProviderAccountId,
) -> Result<(), Value> {
    quota::remember(state, owner, account);
    let decision = quota::check(state, owner, account).await;
    if !decision.snapshot.available {
        return Err(reject(parent, None, QUOTA, decision.reason));
    }
    // A second provider refusal may have settled while usage was refreshing.
    // Serialize our last pause check with the durable refusal writer.
    let _refusals = state.sol_delegation_gate.refusals.lock().await;
    if paused(state, parent) {
        return Err(pause_refusal(parent, None));
    }
    Ok(())
}

/// A missing/unavailable target account in a legacy context is a definite
/// quota refusal, not an unknown creation effect.
pub fn account_unavailable(
    state: &AppState,
    parent: &SessionMeta,
    preset: &str,
    owner: &str,
    code: &str,
) -> Value {
    quota::unavailable(state, owner);
    reject(
        parent,
        Some(preset),
        QUOTA,
        &format!("No Codex account could be resolved ({code})."),
    )
}

/// Cache-only status accessor. No Store, Machine, Provider, or refresh work
/// occurs here (including on a cold Controller).
pub fn snapshot(state: &AppState, owner: &str) -> Option<GateSnapshot> {
    quota::snapshot(state, owner)
}

pub fn status(state: &AppState, meta: &SessionMeta) -> Value {
    gate_view(state, meta).0
}

pub fn view(state: &AppState, meta: &SessionMeta) -> Value {
    let (mut gate, active) = gate_view(state, meta);
    gate["active"] = json!(active);
    gate["max"] = json!(max_active(state));
    gate
}

fn gate_view(state: &AppState, meta: &SessionMeta) -> (Value, usize) {
    let account = meta
        .owner_user_id
        .as_deref()
        .and_then(|owner| snapshot(state, owner));
    let remaining = account
        .as_ref()
        .and_then(|snapshot| snapshot.remaining_percent);
    let active = slots::active(state, meta);
    let current = if let Some(until) = refusals::paused_until(state, meta) {
        Some(GateSnapshot {
            paused_until_ms: Some(until),
            ..GateSnapshot::new(false, PAUSED, remaining)
        })
    } else if active >= max_active(state) {
        Some(GateSnapshot::new(false, BUSY, remaining))
    } else {
        account
    };
    (
        current.map_or_else(
            || json!({"available":null,"reason":"unknown"}),
            |snapshot| json!(snapshot),
        ),
        active,
    )
}

/// A watch belongs to the original delegating parent (or the session that
/// took over its work) and owner. Older task
/// fixtures/records may lack a planner field; their watch is the attribution.
pub(in crate::server) fn delegation(
    hub: &Hub,
    sender: &str,
    owner: Option<&str>,
    target: &str,
) -> Option<(String, Value)> {
    let meta = hub.session_info(target)?.meta;
    if meta.owner_user_id.as_deref() != owner {
        return None;
    }
    let setting = hub.setting(&format!("{DELEGATION_TASK_PREFIX}{target}"))?;
    if setting["planner"]
        .as_str()
        .is_some_and(|planner| planner != sender && !hub.continues_session(sender, planner))
    {
        return None;
    }
    Some((meta.provider, setting))
}

pub(in crate::server) fn delegated_codex(
    hub: &Hub,
    sender: &str,
    owner: Option<&str>,
    target: &str,
) -> bool {
    delegation(hub, sender, owner, target).is_some_and(|(provider, _)| provider == "codex")
}

#[cfg(test)]
mod tests;
