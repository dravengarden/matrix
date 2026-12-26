//! Store-backed approval admission and decisions (`chg-0hf36e` §3).
//!
//! `managed_call_approvals` is the authority: a lookup is verified against
//! the canonical [`fingerprint`] of the call's authorization-relevant inputs,
//! a different fingerprint under a live key is an `approval_request_conflict`
//! and never inherits the earlier decision, and admission consumes only the
//! exact decided `(approval_id, request_fingerprint)` instance. The in-memory
//! [`Approvals`] projection follows every durable transition.

use std::collections::BTreeSet;
use std::sync::Arc;
use std::time::{Duration, Instant};

use serde_json::{Value, json};

use super::super::coordinator::{error, ledger_unavailable};
use super::{
    ApprovalKey, ApprovalScope, Approvals, Asked, CONFLICT_CODE, DECIDED_TTL, DecidedEntry,
    Decision, DeferredCall, Gate, MAX_WAITING, MCP_WAITING_TTL, PRESET_APPROVAL_REASON, asked,
    launch, waiting_launch,
};
use crate::core::WorkOwner;
use crate::managed_calls::{OutputFormat, Request, review};
use crate::server::AppState;
use crate::store::session_fence;
use crate::store::{
    ApprovalDecisionInput, ApprovalLookup, ApprovalNoticeInput, ApprovalNoticeOutcome,
    ApprovalScopeKind, ApprovalState, DecideApprovalOutcome, DeferredDispatchState,
    ManagedCallApproval, NewApproval, PolicyApplyState, RecordApprovalOutcome, Store,
};

/// How long a durable `waiting` row stays live without a decision. The
/// prompt itself still disappears `WAITING_TTL` after the agent stops asking;
/// the durable horizon only keeps the instance (and its id) stable while the
/// agent keeps resubmitting and across a Controller restart.
const DURABLE_WAITING_TTL: Duration = MCP_WAITING_TTL;

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

fn ms(duration: Duration) -> i64 {
    i64::try_from(duration.as_millis()).unwrap_or(i64::MAX)
}

/// Canonical SHA-256 over a call's authorization-relevant inputs. The
/// transient `notify` label is excluded; an unbound Auto review's internal
/// output schema normalizes to text exactly as admission replay accepts
/// that flip (`coordinator/replay.rs`). Every other output schema counts.
pub fn fingerprint(requested: &str, preset: Option<&str>, request: &Request) -> String {
    let mut labels = request.labels.clone();
    labels.remove(review::NOTIFY);
    let unbound_auto_review = requested == crate::server::agent_tools::AUTO
        && request.purpose.is_review()
        && !request.labels.contains_key(review::TASK)
        && !request.labels.contains_key(review::BASE);
    let output = match &request.output {
        OutputFormat::JsonSchema { schema }
            if unbound_auto_review && *schema == review::output_schema() =>
        {
            json!(OutputFormat::Text {})
        }
        other => json!(other),
    };
    crate::managed_calls::canonical_digest(&json!({
        "requested_agent": requested,
        "purpose": request.purpose,
        "access": request.access,
        "preset": preset,
        "instruction": request.instruction,
        "context": request.context,
        "conversation": request.conversation,
        "routing": request.routing,
        "output": output,
        "labels": labels,
    }))
}

/// A retryable refusal for an unreadable approval ledger.
fn unavailable(error: anyhow::Error) -> Value {
    tracing::warn!(%error, "managed-call approval ledger unavailable");
    ledger_unavailable()
}

/// The refusal for a retry whose inputs differ from its live approval.
pub fn conflict(approval_id: Option<&str>) -> Value {
    let mut refusal = error(CONFLICT_CODE, "not_submitted");
    if let Some(id) = approval_id {
        refusal["approval_request_id"] = json!(id);
    }
    refusal["error"]["hint"] = json!(
        "This request id already waits for (or holds) an owner decision for different call \
         inputs. Retry the original inputs unchanged, or use a new request id."
    );
    refusal
}

/// A policy-refused request (`calls_disabled` / `policy_denied`): record it
/// durably and report what a person decided for it.
pub async fn gate_policy(
    state: &AppState,
    parent: &str,
    request: &Request,
    (submitted, policy_agent): (&str, &str),
    preset: Option<&str>,
    reason: &'static str,
) -> Result<(Gate, Option<String>), Value> {
    let fingerprint = fingerprint(submitted, preset, request);
    let asked = asked(
        request,
        (policy_agent, &fingerprint),
        reason,
        preset.map(str::to_owned),
        None,
        String::new(),
    );
    gate(state, parent, request, ApprovalScope::Policy, asked).await
}

/// A restricted-preset request: record it durably (with its pre-admission
/// deferred MCP call) and report what a person decided for it.
pub async fn gate_preset(
    state: &AppState,
    parent: &str,
    request: &Request,
    (provider, requested): (&str, &str),
    preset: &str,
    deferred: Option<DeferredCall>,
) -> Result<(Gate, Option<String>), Value> {
    let fingerprint = fingerprint(requested, Some(preset), request);
    let asked = asked(
        request,
        (provider, &fingerprint),
        PRESET_APPROVAL_REASON,
        Some(preset.to_owned()),
        deferred,
        String::new(),
    );
    let scope = ApprovalScope::Preset(preset.to_owned());
    gate(state, parent, request, scope, asked).await
}

/// Whether a person already decided this restricted-preset request, without
/// asking. `Some(Gate::Conflict)` when the decision was for other inputs.
pub async fn check_preset_durable(
    state: &AppState,
    parent: &str,
    request: &Request,
    requested: &str,
    preset: &str,
) -> Result<Option<Gate>, Value> {
    let approvals = &state.managed_calls.approvals;
    let fingerprint = fingerprint(requested, Some(preset), request);
    let key = ApprovalKey {
        request_id: request.request_id.clone(),
        scope: ApprovalScope::Preset(preset.to_owned()),
    };
    let Some(store) = state.store.as_ref() else {
        return Ok(approvals.decided_gate(parent, &key, &fingerprint));
    };
    let lookup = store
        .check_approval(
            parent,
            &request.request_id,
            ApprovalScopeKind::Preset,
            preset,
            &fingerprint,
            now_ms(),
        )
        .await
        .map_err(unavailable)?;
    Ok(match lookup {
        ApprovalLookup::Conflict(_) => Some(Gate::Conflict),
        ApprovalLookup::Found(row) if row.state == ApprovalState::Decided => {
            Some(approvals.project_decided(&row))
        }
        ApprovalLookup::Found(_) | ApprovalLookup::Missing => None,
    })
}

async fn gate(
    state: &AppState,
    parent: &str,
    request: &Request,
    scope: ApprovalScope,
    asked: Asked,
) -> Result<(Gate, Option<String>), Value> {
    let approvals = &state.managed_calls.approvals;
    let Some(store) = state.store.as_ref() else {
        return Err(ledger_unavailable());
    };
    let now = now_ms();
    let (kind, value) = scope.durable();
    let lookup = store
        .check_approval(
            parent,
            &request.request_id,
            kind,
            value,
            &asked.fingerprint,
            now,
        )
        .await
        .map_err(unavailable)?;
    match lookup {
        ApprovalLookup::Conflict(row) => return Ok((Gate::Conflict, Some(row.approval_id))),
        ApprovalLookup::Found(row) => return Ok(approvals.project(&row, asked)),
        ApprovalLookup::Missing => {}
    }
    if approvals.waiting_count(parent) >= MAX_WAITING {
        let mut refusal = error("capacity", "not_submitted");
        refusal["error"]["reason"] = json!("approval_queue_full");
        refusal["error"]["hint"] =
            json!("No approval was requested. The owner must resolve pending requests first.");
        return Err(refusal);
    }
    let approval = NewApproval {
        approval_id: super::approval_id(),
        parent_session_id: parent.to_owned(),
        request_id: request.request_id.clone(),
        scope_kind: kind,
        scope_value: value.to_owned(),
        request_fingerprint: asked.fingerprint.clone(),
        agent: asked.agent.clone(),
        purpose_json: asked.purpose.to_string(),
        summary: asked.summary.clone(),
        reason: asked.reason.to_owned(),
        preset: asked.preset.clone(),
        deferred_call_json: asked.deferred.as_ref().map(launch::encode),
        expires_at_ms: now.saturating_add(ms(DURABLE_WAITING_TTL)),
        now_ms: now,
    };
    let recorded = if state.hub.work_owner(parent) == WorkOwner::Actor {
        store.record_approval_of_actor(&approval).await
    } else {
        store.record_pending_approval(&approval).await
    };
    match recorded {
        Err(error) => Err(unavailable(error)),
        Ok(RecordApprovalOutcome::Recorded {
            approval,
            prompt_revision,
        }) => {
            let gate = approvals.project(&approval, asked);
            approvals.raise_revision(parent, prompt_revision);
            Ok(gate)
        }
        Ok(RecordApprovalOutcome::Existing(row)) => Ok(approvals.project(&row, asked)),
        Ok(RecordApprovalOutcome::Conflict(row)) => Ok((Gate::Conflict, Some(row.approval_id))),
        Ok(RecordApprovalOutcome::ParentUnavailable) => {
            Err(error("session_unavailable", "not_submitted"))
        }
        Ok(RecordApprovalOutcome::ParentHasMoved) => {
            Err(error(session_fence::HAS_MOVED, "not_submitted"))
        }
    }
}

/// An admitted request no longer needs its decision: consume only the exact
/// decided instances matching `fingerprint`. Returns the approval id a person
/// decided for it (preferring a preset approval), for the call's transcript
/// anchor.
pub fn note_admitted(
    state: &AppState,
    parent: &str,
    request_id: &str,
    fingerprints: &[&str],
) -> Option<String> {
    let consumed = state
        .managed_calls
        .approvals
        .consume_matching(parent, request_id, fingerprints);
    let shown = consumed
        .iter()
        .find(|(_, _, preset)| *preset)
        .or_else(|| consumed.first())
        .map(|(id, _, _)| id.clone());
    if let Some(store) = state.store.clone()
        && !consumed.is_empty()
        && let Ok(runtime) = tokio::runtime::Handle::try_current()
    {
        let parent = parent.to_owned();
        runtime.spawn(async move {
            for (id, fingerprint, _) in consumed {
                if let Err(error) = store
                    .mark_approval_admitted(&parent, &id, &fingerprint, now_ms())
                    .await
                {
                    tracing::warn!(%error, approval = %id, "approval admission not recorded");
                }
            }
        });
    }
    shown
}

/// Outcome of a person's answer.
pub enum Decided {
    /// Nothing the person saw is still waiting.
    Stale,
    /// The decision could not be recorded (parent gone or Store unavailable).
    Unavailable,
    Applied,
}

/// Apply a person's decision to the presented requests still waiting.
pub async fn decide(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    decision: Decision,
    presented: Option<&[String]>,
) -> Decided {
    let parent = &meta.id;
    let approvals = &state.managed_calls.approvals;
    if let Some(decided) = waiting_launch::answer(state, parent, decision, presented).await {
        return decided;
    }
    let targets = approvals.targets(parent, presented);
    let Some(store) = state.store.clone() else {
        return decide_in_memory(state, meta, decision, &targets);
    };
    // Every admission records its approval durably; an instance only the
    // in-memory API recorded (no Store row) is decided in memory alone.
    let mut durable_targets = Vec::with_capacity(targets.len());
    let mut memory_only = Vec::new();
    for target in targets {
        match store
            .managed_call_approval(parent, &target.approval_id)
            .await
        {
            Ok(Some(_)) => durable_targets.push(target),
            Ok(None) => memory_only.push(target),
            Err(error) => {
                tracing::warn!(%error, session = %parent, "approval decision unreadable");
                return Decided::Unavailable;
            }
        }
    }
    let in_memory = decide_in_memory(state, meta, decision, &memory_only);
    if durable_targets.is_empty() {
        return in_memory;
    }
    let targets = durable_targets;
    let clear_generation = store.session_widget_generation(parent).await.unwrap_or(0);
    let inputs: Vec<ApprovalDecisionInput> = targets
        .iter()
        .map(|target| ApprovalDecisionInput {
            approval_id: target.approval_id.clone(),
            decision: decision.durable(),
            decline_notice: (decision == Decision::Decline).then(|| ApprovalNoticeInput {
                notice_text: launch::declined_text(target),
                clear_generation,
            }),
        })
        .collect();
    let outcome = store
        .decide_approval_batch(parent, &inputs, ms(DECIDED_TTL), now_ms())
        .await;
    let (decided, revision) = match outcome {
        Ok(DecideApprovalOutcome::Decided {
            decided,
            prompt_revision,
        }) => (decided, prompt_revision),
        Ok(DecideApprovalOutcome::ParentUnavailable) => return Decided::Unavailable,
        Err(error) => {
            tracing::warn!(%error, session = %parent, "approval decision not recorded");
            return Decided::Unavailable;
        }
    };
    for target in &targets {
        if !decided
            .iter()
            .any(|row| row.approval_id == target.approval_id)
        {
            approvals.forget(parent, &target.approval_id);
        }
    }
    let projected: Vec<(String, Decision, bool)> = decided
        .iter()
        .map(|row| (row.approval_id.clone(), decision, pending_launch(row)))
        .collect();
    approvals.apply_decided(parent, &projected);
    if let Some(revision) = revision {
        approvals.raise_revision(parent, revision);
    }
    if decided.is_empty() {
        return in_memory;
    }
    let policy: Vec<ManagedCallApproval> = decided
        .iter()
        .filter(|row| row.policy_apply_state == Some(PolicyApplyState::Pending))
        .cloned()
        .collect();
    apply_policy(state, &store, meta, &policy).await;
    for row in &decided {
        if row.deferred_dispatch_state == Some(DeferredDispatchState::Notified)
            && let Some(input) = inputs.iter().find(|i| i.approval_id == row.approval_id)
            && let Some(notice) = &input.decline_notice
        {
            launch::enqueue_notice(
                state,
                row,
                ApprovalNoticeOutcome::Declined,
                &notice.notice_text,
            )
            .await;
        }
    }
    let pending: Vec<ManagedCallApproval> = decided.into_iter().filter(pending_launch).collect();
    if !pending.is_empty() {
        launch::spawn(Arc::clone(state), pending);
    }
    Decided::Applied
}

/// Decide projection-only instances (no Store, or never recorded durably).
fn decide_in_memory(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    decision: Decision,
    targets: &[super::Target],
) -> Decided {
    if targets.is_empty() {
        return Decided::Stale;
    }
    let decided: Vec<(String, Decision, bool)> = targets
        .iter()
        .map(|target| (target.approval_id.clone(), decision, false))
        .collect();
    let batch = state
        .managed_calls
        .approvals
        .apply_decided(&meta.id, &decided);
    if decision == Decision::Session && !batch.policy_agents.is_empty() {
        crate::server::agent_tools::allow_session(state, meta, &batch.policy_agents);
    }
    launch::declined_without_store(state, &meta.id, decision, batch.deferred);
    Decided::Applied
}

pub(super) fn pending_launch(row: &ManagedCallApproval) -> bool {
    row.state == ApprovalState::Decided
        && row.deferred_dispatch_state == Some(DeferredDispatchState::Pending)
}

/// Widen the session's policy for the decided `Decision::Session` policy
/// rows (only their agents), then record each widening as applied once the
/// settings write is durable. Idempotent; startup recovery replays it.
pub(super) async fn apply_policy(
    state: &AppState,
    store: &Store,
    meta: &crate::core::SessionMeta,
    rows: &[ManagedCallApproval],
) {
    let agents: Vec<String> = rows
        .iter()
        .map(|row| row.agent.clone())
        .collect::<BTreeSet<_>>()
        .into_iter()
        .collect();
    if agents.is_empty() {
        return;
    }
    let _policy_guard = state
        .managed_calls
        .approvals
        .policy_lock(&meta.id)
        .lock_owned()
        .await;
    crate::server::agent_tools::allow_session(state, meta, &agents);
    let Some(barrier) = state.hub.store_barrier_for(std::slice::from_ref(&meta.id)) else {
        tracing::warn!(session = %meta.id, "session policy widening store barrier unavailable");
        return;
    };
    if !matches!(barrier.await, Ok(Ok(true))) {
        tracing::warn!(session = %meta.id, "session policy widening not yet durable");
        return;
    }
    // Verify the exact widened session-tools setting reached the Store so a
    // bounded-queue drop of PutSetting before the barrier never marks the
    // approval applied without durable authorization.
    let key = format!(
        "{}{}",
        crate::core::settings_keys::SESSION_TOOLS_PREFIX,
        meta.id
    );
    let expected = state.hub.setting(&key);
    match store.get_setting(&key).await {
        Ok(persisted) if persisted == expected => {}
        _ => {
            tracing::warn!(
                session = %meta.id,
                "session policy widening setting missing from Store after barrier; retaining pending"
            );
            return;
        }
    }
    for row in rows {
        if let Err(error) = store
            .mark_approval_policy_applied(&meta.id, &row.approval_id, now_ms())
            .await
        {
            tracing::warn!(%error, approval = %row.approval_id, "policy apply not recorded");
        }
    }
}

impl Approvals {
    /// Mirror a live durable row (`waiting` or `decided`) and report its gate.
    pub(super) fn project(
        &self,
        row: &ManagedCallApproval,
        mut asked: Asked,
    ) -> (Gate, Option<String>) {
        if row.state != ApprovalState::Waiting {
            return (self.project_decided(row), Some(row.approval_id.clone()));
        }
        asked.approval_id.clone_from(&row.approval_id);
        asked.fingerprint.clone_from(&row.request_fingerprint);
        if let Some(call) = asked.deferred.as_mut() {
            call.approval_id.clone_from(&row.approval_id);
        }
        let key = ApprovalKey {
            request_id: row.request_id.clone(),
            scope: ApprovalScope::of(row),
        };
        let mut parents = self.parents.lock();
        let entry = parents.entry(row.parent_session_id.clone()).or_default();
        entry.ask(key, asked, Instant::now());
        (Gate::Pending, Some(row.approval_id.clone()))
    }

    /// Mirror a decided durable row; a pending deferred launch stays pinned.
    pub(super) fn project_decided(&self, row: &ManagedCallApproval) -> Gate {
        // Keep both kinds of unfinished work pinned just as the Store does.
        if row.state != ApprovalState::Decided
            || (row.expires_at_ms <= now_ms()
                && !pending_launch(row)
                && row.policy_apply_state != Some(PolicyApplyState::Pending))
        {
            return Gate::Declined;
        }
        let decision = row
            .decision
            .map_or(Decision::Decline, Decision::from_durable);
        let elapsed = row.decided_at_ms.map_or(0, |at| {
            u64::try_from(now_ms().saturating_sub(at)).unwrap_or(0)
        });
        let now = Instant::now();
        let at = now
            .checked_sub(Duration::from_millis(elapsed))
            .unwrap_or(now);
        let key = ApprovalKey {
            request_id: row.request_id.clone(),
            scope: ApprovalScope::of(row),
        };
        let mut parents = self.parents.lock();
        let entry = parents.entry(row.parent_session_id.clone()).or_default();
        if entry.waiting.remove(&key).is_some() {
            entry.order.retain(|k| *k != key);
            entry.revision += 1;
        }
        entry.decided.insert(
            key,
            DecidedEntry {
                decision,
                at,
                approval_id: row.approval_id.clone(),
                fingerprint: row.request_fingerprint.clone(),
                pinned: pending_launch(row),
            },
        );
        match decision {
            Decision::Decline => Gate::Declined,
            Decision::Once | Decision::Session => Gate::Approved,
        }
    }

    pub(super) fn waiting_count(&self, parent: &str) -> usize {
        self.parents
            .lock()
            .get(parent)
            .map_or(0, |entry| entry.waiting.len())
    }

    /// In-memory decided gate of a key, verified against `fingerprint`.
    pub(super) fn decided_gate(
        &self,
        parent: &str,
        key: &ApprovalKey,
        fingerprint: &str,
    ) -> Option<Gate> {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        let entry = parents.get_mut(parent)?;
        entry.prune(now);
        let decided = entry.decided.get(key)?;
        Some(if decided.fingerprint != fingerprint {
            Gate::Conflict
        } else if decided.decision == Decision::Decline {
            Gate::Declined
        } else {
            Gate::Approved
        })
    }
}
