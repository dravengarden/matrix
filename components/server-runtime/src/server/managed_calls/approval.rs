//! Agent calls a session's policy refused, waiting for a person.
//!
//! An agent whose call is refused because calls are off (or its target is not
//! allowed) keeps resubmitting the same request while it waits. Each refusal
//! refreshes one prompt per parent session that aggregates every waiting
//! request. Every waiting request has a stable `approval_request_id`, and the
//! prompt carries the `request_ids` it presents and a `prompt_revision` that
//! advances whenever that set changes. A decision applies only to the
//! presented requests still waiting: one that arrived after the person saw
//! the prompt never inherits an earlier "once" and gets a refreshed prompt
//! instead (docs/background-tasks.md §5). A request nobody resubmits drops out
//! of the prompt after `WAITING_TTL`, and a recorded decision older than
//! `DECIDED_TTL` is not applied.
//!
//! With a Store, `managed_call_approvals` is the authority (`chg-0hf36e`):
//! every approval instance is bound to the canonical [`fingerprint`] of its
//! call inputs and survives a Controller restart, and a `Decision::Session`
//! policy widening or an approved pre-admission deferred call is recovered
//! at start ([`spawn_recovery`]). The [`Approvals`] map below is then the
//! live projection that prompts, overlays and synchronous checks read.
//! Without a Store (unit tests) it is the whole state.

mod durable;
mod launch;
mod recovery;
mod waiting_launch;

use std::collections::{BTreeSet, HashMap, HashSet};
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde::Deserialize;
use serde_json::{Value, json};

use super::super::background_tasks::CallOrigin;
use crate::managed_calls::Request;

pub use durable::{
    Decided as DecideOutcome, check_preset_durable, conflict, decide, fingerprint, gate_policy,
    gate_preset, note_admitted,
};
#[cfg(test)]
pub use launch::ensure_approval_notice;
pub use recovery::spawn as spawn_recovery;
#[cfg(test)]
pub(in crate::server) use waiting_launch::tests as made_up_launches;
pub(super) use waiting_launch::withdraw_all;

pub const PRESET_APPROVAL_REASON: &str = "preset_approval_required";
/// A retry under a live approval key whose call inputs differ from the ones
/// the approval was recorded for; it never inherits the earlier decision.
pub const CONFLICT_CODE: &str = "approval_request_conflict";

const WAITING_TTL: Duration = Duration::from_secs(15);
const MCP_WAITING_TTL: Duration = Duration::from_secs(15 * 60);
const DECIDED_TTL: Duration = Duration::from_secs(30 * 60);
const MAX_WAITING: usize = 32;
const MAX_SHOWN: usize = 8;

#[derive(Clone, Copy, Debug, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Decision {
    /// Admit the waiting requests without changing the session's policy.
    Once,
    /// Turn calls on for this session and allow the requested agents.
    Session,
    Decline,
}

impl Decision {
    const fn durable(self) -> crate::store::ApprovalDecision {
        match self {
            Self::Once => crate::store::ApprovalDecision::Once,
            Self::Session => crate::store::ApprovalDecision::Session,
            Self::Decline => crate::store::ApprovalDecision::Decline,
        }
    }

    const fn from_durable(decision: crate::store::ApprovalDecision) -> Self {
        match decision {
            crate::store::ApprovalDecision::Once => Self::Once,
            crate::store::ApprovalDecision::Session => Self::Session,
            crate::store::ApprovalDecision::Decline => Self::Decline,
        }
    }
}

/// What a refused request may do now.
#[derive(Debug, PartialEq, Eq)]
pub enum Gate {
    Approved,
    Declined,
    Pending,
    /// The live approval of this key was recorded for other call inputs
    /// (`approval_request_conflict`).
    Conflict,
}

/// Separate approval scopes so a `calls_disabled`/`policy_denied` approval
/// never silently authorizes a restricted preset (such as `astra-max`).
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
enum ApprovalScope {
    Policy,
    Preset(String),
}

impl ApprovalScope {
    fn durable(&self) -> (crate::store::ApprovalScopeKind, &str) {
        match self {
            Self::Policy => (crate::store::ApprovalScopeKind::Policy, ""),
            Self::Preset(preset) => (crate::store::ApprovalScopeKind::Preset, preset),
        }
    }

    fn of(row: &crate::store::ManagedCallApproval) -> Self {
        match row.scope_kind {
            crate::store::ApprovalScopeKind::Policy => Self::Policy,
            crate::store::ApprovalScopeKind::Preset => Self::Preset(row.scope_value.clone()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Hash)]
struct ApprovalKey {
    request_id: String,
    scope: ApprovalScope,
}

/// Deferred MCP call held while waiting for owner approval of a restricted
/// preset; launched automatically on Allow or notified on Decline.
#[derive(Clone)]
pub struct DeferredCall {
    pub approval_id: String,
    pub requested: String,
    pub request: Request,
    pub preset: Option<String>,
    pub origin: CallOrigin,
}

/// Result of applying a human decision to the presented waiting requests.
pub struct DecidedBatch {
    /// Agents whose `calls_disabled`/`policy_denied` requests were decided.
    /// Only these may widen SessionTools on `Decision::Session`.
    pub policy_agents: Vec<String>,
    /// Deferred MCP calls whose preset approval was decided.
    pub deferred: Vec<DeferredCall>,
}

/// One presented waiting request a decision targets.
struct Target {
    approval_id: String,
    request_id: String,
    preset: Option<String>,
    deferred: Option<DeferredCall>,
}

/// Fields of a waiting request, as recorded or rehydrated.
struct Asked {
    approval_id: String,
    fingerprint: String,
    agent: String,
    purpose: Value,
    summary: String,
    reason: &'static str,
    preset: Option<String>,
    ttl: Duration,
    deferred: Option<DeferredCall>,
}

struct Waiting {
    asked: Asked,
    seen: Instant,
}

struct DecidedEntry {
    decision: Decision,
    at: Instant,
    approval_id: String,
    fingerprint: String,
    /// An approved pre-admission deferred launch: exempt from `DECIDED_TTL`
    /// until its launch settles.
    pinned: bool,
}

#[derive(Default)]
struct Parent {
    waiting: HashMap<ApprovalKey, Waiting>,
    order: Vec<ApprovalKey>,
    decided: HashMap<ApprovalKey, DecidedEntry>,
    /// Advances whenever the waiting set changes.
    revision: u64,
}

impl Parent {
    fn prune(&mut self, now: Instant) {
        let before = self.waiting.len();
        self.waiting
            .retain(|_, waiting| now.duration_since(waiting.seen) < waiting.asked.ttl);
        if self.waiting.len() != before {
            self.revision += 1;
        }
        self.order.retain(|key| self.waiting.contains_key(key));
        self.decided
            .retain(|_, entry| entry.pinned || now.duration_since(entry.at) < DECIDED_TTL);
    }

    fn is_empty(&self) -> bool {
        self.waiting.is_empty() && self.decided.is_empty()
    }

    /// The decided gate of a key, or a conflict with its waiting instance.
    fn gate(&self, key: &ApprovalKey, fingerprint: &str) -> Option<(Gate, String)> {
        if let Some(entry) = self.decided.get(key) {
            let gate = if entry.fingerprint != fingerprint {
                Gate::Conflict
            } else if entry.decision == Decision::Decline {
                Gate::Declined
            } else {
                Gate::Approved
            };
            return Some((gate, entry.approval_id.clone()));
        }
        self.waiting
            .get(key)
            .filter(|waiting| waiting.asked.fingerprint != fingerprint)
            .map(|waiting| (Gate::Conflict, waiting.asked.approval_id.clone()))
    }

    /// Record or refresh a waiting request. A key whose durable instance was
    /// replaced (it elapsed while the agent kept asking) takes the new id.
    fn ask(&mut self, key: ApprovalKey, asked: Asked, now: Instant) {
        if let Some(waiting) = self.waiting.get_mut(&key) {
            if waiting.asked.approval_id != asked.approval_id {
                waiting.asked = asked;
                waiting.seen = now;
                self.revision += 1;
                return;
            }
            waiting.seen = now;
            waiting.asked.reason = asked.reason;
            waiting.asked.ttl = waiting.asked.ttl.max(asked.ttl);
            if waiting.asked.deferred.is_none() {
                waiting.asked.deferred = asked.deferred;
            }
            if let Some(deferred) = waiting.asked.deferred.as_mut() {
                deferred.approval_id.clone_from(&waiting.asked.approval_id);
            }
            return;
        }
        self.decided.remove(&key);
        self.order.push(key.clone());
        self.revision += 1;
        self.waiting.insert(key, Waiting { asked, seen: now });
    }
}

#[derive(Default)]
pub struct Approvals {
    parents: Mutex<HashMap<String, Parent>>,
    /// Approval ids whose deferred launch runs in this process now.
    launching: Mutex<HashSet<String>>,
    launches: waiting_launch::Launches,
    /// Per-parent serialization of `Decision::Session` policy widenings.
    policy_locks: Mutex<HashMap<String, std::sync::Arc<tokio::sync::Mutex<()>>>>,
}

impl Approvals {
    pub(super) fn policy_lock(&self, parent: &str) -> std::sync::Arc<tokio::sync::Mutex<()>> {
        self.policy_locks
            .lock()
            .entry(parent.to_owned())
            .or_default()
            .clone()
    }
}

fn approval_id() -> String {
    let mut bytes = [0u8; 12];
    rand::RngCore::fill_bytes(&mut rand::rngs::OsRng, &mut bytes);
    format!(
        "apr-{}",
        bytes.iter().map(|b| format!("{b:02x}")).collect::<String>()
    )
}

/// A short, human label: the request's labels when it has any, else the
/// first line of its instruction.
fn summary(request: &Request) -> String {
    let text = if request.labels.is_empty() {
        request
            .instruction
            .lines()
            .map(str::trim)
            .find(|line| !line.is_empty())
            .unwrap_or_default()
            .to_owned()
    } else {
        request
            .labels
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect::<Vec<_>>()
            .join(" ")
    };
    let mut short: String = text.chars().take(120).collect();
    if short.len() < text.len() {
        short.push('…');
    }
    short
}

/// The refusal reason a recorded approval carries, as the prompt constant.
fn static_reason(reason: &str) -> &'static str {
    match reason {
        "calls_disabled" => "calls_disabled",
        "policy_denied" => "policy_denied",
        _ => PRESET_APPROVAL_REASON,
    }
}

/// The waiting fields of a refused request (its id is assigned on record).
fn asked(
    request: &Request,
    (agent, fingerprint): (&str, &str),
    reason: &'static str,
    preset: Option<String>,
    deferred: Option<DeferredCall>,
    approval_id: String,
) -> Asked {
    let ttl = if deferred.is_some() {
        MCP_WAITING_TTL
    } else {
        WAITING_TTL
    };
    Asked {
        approval_id,
        fingerprint: fingerprint.to_owned(),
        agent: agent.to_owned(),
        purpose: serde_json::to_value(request.purpose).unwrap_or(Value::Null),
        summary: summary(request),
        reason,
        preset,
        ttl,
        deferred,
    }
}

impl Approvals {
    /// Record a policy-refused request (`calls_disabled` / `policy_denied`) and
    /// report what a person decided for it. In-memory only; admission uses
    /// the Store-backed [`gate_policy`].
    pub fn refused(
        &self,
        parent: &str,
        request: &Request,
        agent: &str,
        reason: &'static str,
    ) -> Gate {
        let fingerprint = fingerprint(agent, None, request);
        let asked = asked(
            request,
            (agent, &fingerprint),
            reason,
            None,
            None,
            String::new(),
        );
        self.refused_asked(parent, &request.request_id, ApprovalScope::Policy, asked)
            .0
    }

    /// Check whether a person already decided a restricted-preset approval for
    /// `(parent, request_id, preset)` without creating a new waiting prompt.
    pub fn check_preset(&self, parent: &str, request_id: &str, preset: &str) -> Option<Gate> {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        let entry = parents.get_mut(parent)?;
        entry.prune(now);
        let key = ApprovalKey {
            request_id: request_id.to_owned(),
            scope: ApprovalScope::Preset(preset.to_owned()),
        };
        entry.decided.get(&key).map(|entry| match entry.decision {
            Decision::Decline => Gate::Declined,
            Decision::Once | Decision::Session => Gate::Approved,
        })
    }

    /// Record a restricted-preset request (`preset_approval_required`) and
    /// report what a person decided for it plus its `approval_request_id`.
    /// In-memory only; admission uses the Store-backed [`gate_preset`].
    pub fn refused_preset(
        &self,
        parent: &str,
        request: &Request,
        agent: &str,
        preset: &str,
        deferred: Option<DeferredCall>,
    ) -> (Gate, Option<String>) {
        let fingerprint = fingerprint(agent, Some(preset), request);
        let asked = asked(
            request,
            (agent, &fingerprint),
            PRESET_APPROVAL_REASON,
            Some(preset.to_owned()),
            deferred,
            String::new(),
        );
        let scope = ApprovalScope::Preset(preset.to_owned());
        self.refused_asked(parent, &request.request_id, scope, asked)
    }

    /// In-memory admission of a refused request.
    fn refused_asked(
        &self,
        parent: &str,
        request_id: &str,
        scope: ApprovalScope,
        mut asked: Asked,
    ) -> (Gate, Option<String>) {
        let now = Instant::now();
        let key = ApprovalKey {
            request_id: request_id.to_owned(),
            scope,
        };
        let mut parents = self.parents.lock();
        let entry = parents.entry(parent.to_owned()).or_default();
        entry.prune(now);
        if let Some((gate, id)) = entry.gate(&key, &asked.fingerprint) {
            return (gate, Some(id));
        }
        asked.approval_id = match entry.waiting.get(&key) {
            Some(waiting) => waiting.asked.approval_id.clone(),
            None if entry.waiting.len() >= MAX_WAITING => return (Gate::Pending, None),
            None => approval_id(),
        };
        if let Some(call) = asked.deferred.as_mut() {
            call.approval_id.clone_from(&asked.approval_id);
        }
        let id = asked.approval_id.clone();
        entry.ask(key, asked, now);
        (Gate::Pending, Some(id))
    }

    /// An admitted request no longer needs its decision. Returns the approval
    /// request id a person decided for it, if one did (preferring a preset
    /// approval id when both scopes were decided for the same request).
    pub fn admitted(&self, parent: &str, request_id: &str) -> Option<String> {
        let consumed = self.consume(parent, request_id);
        consumed
            .iter()
            .find(|(_, _, preset)| *preset)
            .or_else(|| consumed.first())
            .map(|(id, _, _)| id.clone())
    }

    /// Drop every decision and waiting entry of an admitted request matching
    /// any fingerprint in `fingerprints`; returns the decided
    /// `(approval_id, fingerprint, is_preset)` instances.
    fn consume_matching(
        &self,
        parent: &str,
        request_id: &str,
        fingerprints: &[&str],
    ) -> Vec<(String, String, bool)> {
        let mut parents = self.parents.lock();
        let Some(entry) = parents.get_mut(parent) else {
            return Vec::new();
        };
        let matching: Vec<ApprovalKey> = entry
            .decided
            .iter()
            .filter(|(key, decided)| {
                key.request_id == request_id && fingerprints.contains(&decided.fingerprint.as_str())
            })
            .map(|(key, _)| key.clone())
            .collect();
        let mut consumed = Vec::new();
        for key in matching {
            if let Some(decided) = entry.decided.remove(&key) {
                let preset = matches!(key.scope, ApprovalScope::Preset(_));
                consumed.push((decided.approval_id, decided.fingerprint, preset));
            }
        }
        let before = entry.waiting.len();
        entry.waiting.retain(|key, waiting| {
            !(key.request_id == request_id
                && fingerprints.contains(&waiting.asked.fingerprint.as_str()))
        });
        if entry.waiting.len() != before {
            entry.revision += 1;
        }
        entry.order.retain(|key| entry.waiting.contains_key(key));
        if entry.is_empty() {
            parents.remove(parent);
        }
        consumed
    }

    /// Drop every decision and waiting entry of an admitted request; returns
    /// the decided `(approval_id, fingerprint, is_preset)` instances.
    fn consume(&self, parent: &str, request_id: &str) -> Vec<(String, String, bool)> {
        let mut parents = self.parents.lock();
        let Some(entry) = parents.get_mut(parent) else {
            return Vec::new();
        };
        let matching: Vec<ApprovalKey> = entry
            .decided
            .keys()
            .filter(|key| key.request_id == request_id)
            .cloned()
            .collect();
        let mut consumed = Vec::new();
        for key in matching {
            if let Some(decided) = entry.decided.remove(&key) {
                let preset = matches!(key.scope, ApprovalScope::Preset(_));
                consumed.push((decided.approval_id, decided.fingerprint, preset));
            }
        }
        let before = entry.waiting.len();
        entry.waiting.retain(|key, _| key.request_id != request_id);
        if entry.waiting.len() != before {
            entry.revision += 1;
        }
        entry.order.retain(|key| key.request_id != request_id);
        if entry.is_empty() {
            parents.remove(parent);
        }
        consumed
    }

    /// The presented requests still waiting (every waiting request without
    /// `presented`), in prompt order.
    fn targets(&self, parent: &str, presented: Option<&[String]>) -> Vec<Target> {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        let Some(entry) = parents.get_mut(parent) else {
            return Vec::new();
        };
        entry.prune(now);
        entry
            .order
            .iter()
            .filter_map(|key| entry.waiting.get(key).map(|waiting| (key, waiting)))
            .filter(|(_, waiting)| {
                presented.is_none_or(|ids| ids.contains(&waiting.asked.approval_id))
            })
            .map(|(key, waiting)| Target {
                approval_id: waiting.asked.approval_id.clone(),
                request_id: key.request_id.clone(),
                preset: waiting.asked.preset.clone(),
                deferred: waiting.asked.deferred.clone(),
            })
            .collect()
    }

    /// Apply a decision. With `presented`, only the presented requests that
    /// are still waiting are decided; later arrivals stay pending. Without it
    /// (a Web client older than the binding) every waiting request is decided,
    /// as before. Returns the decided batch, or `None` when none of the
    /// targeted requests is waiting any more. In-memory only; the person's
    /// answer goes through the Store-backed [`decide`].
    pub fn decide_batch(
        &self,
        parent: &str,
        decision: Decision,
        presented: Option<&[String]>,
    ) -> Option<DecidedBatch> {
        let decided: Vec<(String, Decision, bool)> = self
            .targets(parent, presented)
            .into_iter()
            .map(|target| (target.approval_id, decision, false))
            .collect();
        (!decided.is_empty()).then(|| self.apply_decided(parent, &decided))
    }

    /// Move the given waiting instances to decided (`pinned` for an approved
    /// deferred launch).
    fn apply_decided(&self, parent: &str, decided: &[(String, Decision, bool)]) -> DecidedBatch {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        let entry = parents.entry(parent.to_owned()).or_default();
        let mut policy_agents = BTreeSet::new();
        let mut deferred = Vec::new();
        for (id, decision, pinned) in decided {
            let key = entry
                .waiting
                .iter()
                .find(|(_, waiting)| waiting.asked.approval_id == *id)
                .map(|(key, _)| key.clone());
            let Some((key, waiting)) = key.and_then(|key| entry.waiting.remove_entry(&key)) else {
                continue;
            };
            if matches!(key.scope, ApprovalScope::Policy) {
                policy_agents.insert(waiting.asked.agent);
            }
            if let Some(call) = waiting.asked.deferred {
                deferred.push(call);
            }
            entry.decided.insert(
                key,
                DecidedEntry {
                    decision: *decision,
                    at: now,
                    approval_id: id.clone(),
                    fingerprint: waiting.asked.fingerprint,
                    pinned: *pinned,
                },
            );
        }
        entry.order.retain(|key| entry.waiting.contains_key(key));
        entry.revision += 1;
        DecidedBatch {
            policy_agents: policy_agents.into_iter().collect(),
            deferred,
        }
    }

    /// Forget one approval instance (settled, expired or discarded).
    fn forget(&self, parent: &str, approval_id: &str) {
        let mut parents = self.parents.lock();
        let Some(entry) = parents.get_mut(parent) else {
            return;
        };
        let before = entry.waiting.len() + entry.decided.len();
        entry
            .waiting
            .retain(|_, waiting| waiting.asked.approval_id != approval_id);
        entry
            .decided
            .retain(|_, decided| decided.approval_id != approval_id);
        if before != entry.waiting.len() + entry.decided.len() {
            entry.revision += 1;
            entry.order.retain(|key| entry.waiting.contains_key(key));
        }
        if entry.is_empty() {
            parents.remove(parent);
        }
    }

    /// Every approval id this projection holds for a parent.
    fn ids(&self, parent: &str) -> Vec<String> {
        let parents = self.parents.lock();
        parents.get(parent).map_or_else(Vec::new, |entry| {
            entry
                .waiting
                .values()
                .map(|waiting| waiting.asked.approval_id.clone())
                .chain(entry.decided.values().map(|d| d.approval_id.clone()))
                .collect()
        })
    }

    /// Never show a revision below the durable one.
    fn raise_revision(&self, parent: &str, revision: i64) {
        if let Some(entry) = self.parents.lock().get_mut(parent) {
            entry.revision = entry.revision.max(u64::try_from(revision).unwrap_or(0));
        }
    }

    #[cfg(test)]
    pub fn decide(
        &self,
        parent: &str,
        decision: Decision,
        presented: Option<&[String]>,
    ) -> Option<Vec<String>> {
        self.decide_batch(parent, decision, presented)
            .map(|batch| batch.policy_agents)
    }

    /// Whether a person is still being asked about this request.
    pub fn waiting(&self, parent: &str, request_id: &str) -> bool {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        parents.get_mut(parent).is_some_and(|entry| {
            entry.prune(now);
            entry.waiting.keys().any(|key| key.request_id == request_id)
        })
    }

    /// Parent session IDs that currently have a waiting prompt or launch
    /// (used to push active approvals when a WebSocket client connects).
    pub fn active_parents(&self) -> Vec<String> {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        parents.retain(|_, entry| {
            entry.prune(now);
            !entry.is_empty()
        });
        let mut active: BTreeSet<String> = parents
            .iter()
            .filter(|(_, entry)| !entry.waiting.is_empty())
            .map(|(parent, _)| parent.clone())
            .collect();
        active.extend(self.launches.parents());
        active.into_iter().collect()
    }

    /// The parent's prompt, or `None` when nothing waits.
    pub fn view(&self, parent: &str, caller: &str) -> Option<Value> {
        let now = Instant::now();
        let mut parents = self.parents.lock();
        let entry = parents.get_mut(parent)?;
        entry.prune(now);
        if entry.waiting.is_empty() {
            if entry.is_empty() {
                parents.remove(parent);
            }
            return None;
        }
        let waiting: Vec<&Waiting> = entry
            .order
            .iter()
            .filter_map(|key| entry.waiting.get(key))
            .collect();
        let agents: BTreeSet<&str> = waiting.iter().map(|w| w.asked.agent.as_str()).collect();
        // Session-wide off outranks target policy denial, which outranks preset approval.
        let reason = if waiting.iter().any(|w| w.asked.reason == "calls_disabled") {
            "calls_disabled"
        } else if waiting.iter().any(|w| w.asked.reason == "policy_denied") {
            "policy_denied"
        } else {
            PRESET_APPROVAL_REASON
        };
        let ttl_ms = waiting
            .iter()
            .map(|w| {
                w.asked
                    .ttl
                    .saturating_sub(now.duration_since(w.seen))
                    .as_millis() as u64
            })
            .max()
            .unwrap_or(WAITING_TTL.as_millis() as u64)
            .max(1);
        Some(json!({
            "schema": 1,
            "caller": caller,
            "reason": reason,
            "requests": waiting.len(),
            "agents": agents,
            "items": waiting.iter().take(MAX_SHOWN).map(|w| {
                let item = &w.asked;
                let mut obj = json!({
                    "approval_request_id": item.approval_id,
                    "agent": item.agent,
                    "purpose": item.purpose,
                    "summary": item.summary,
                });
                if let Some(preset) = item.preset.as_deref() {
                    obj["preset"] = json!(preset);
                }
                obj
            }).collect::<Vec<_>>(),
            // Every request this prompt presents, including those beyond the
            // shown items: a decision binds to exactly this set.
            "request_ids": waiting.iter().map(|w| w.asked.approval_id.as_str()).collect::<Vec<_>>(),
            "prompt_revision": entry.revision,
            "ttl_ms": ttl_ms,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(id: &str) -> Request {
        serde_json::from_value(json!({
            "schema": 1,
            "request_id": id,
            "purpose": "review",
            "instruction": "\n  Review the change\nmore",
            "context": {"scope": "current-worktree"},
            "access": "read-only",
            "conversation": {"mode": "fresh"},
        }))
        .unwrap()
    }

    #[test]
    fn waiting_requests_share_one_prompt_and_one_decision() {
        let approvals = Approvals::default();
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Pending
        );
        assert_eq!(
            approvals.refused("p", &request("r2"), "claude-code", "policy_denied"),
            Gate::Pending
        );
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Pending
        );
        let view = approvals.view("p", "claude-code").unwrap();
        assert_eq!(view["requests"], 2);
        assert_eq!(view["reason"], "calls_disabled");
        assert_eq!(view["items"][0]["summary"], "Review the change");
        assert_eq!(
            approvals.decide("p", Decision::Once, None),
            Some(vec!["claude-code".to_owned(), "codex".to_owned()])
        );
        assert!(approvals.view("p", "claude-code").is_none());
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Approved
        );
        assert!(
            approvals
                .admitted("p", "r1")
                .is_some_and(|id| id.starts_with("apr-"))
        );
        // Admission consumes a once-approval.
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Pending
        );
        assert_eq!(
            approvals
                .decide("p", Decision::Decline, None)
                .unwrap()
                .len(),
            1
        );
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Declined
        );
        assert!(approvals.decide("other", Decision::Once, None).is_none());
    }

    // T10: a request that arrives after the prompt was presented is not
    // admitted by the earlier "once"; it gets a refreshed prompt.
    #[test]
    fn t10_a_decision_binds_to_the_presented_requests_only() {
        let approvals = Approvals::default();
        approvals.refused("p", &request("r1"), "codex", "calls_disabled");
        let shown = approvals.view("p", "claude-code").unwrap();
        let presented: Vec<String> = shown["request_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_owned())
            .collect();
        assert_eq!(presented.len(), 1);
        assert_eq!(
            shown["items"][0]["approval_request_id"],
            presented[0].as_str()
        );
        let revision = shown["prompt_revision"].as_u64().unwrap();
        // r2 arrives after the person saw the prompt.
        approvals.refused("p", &request("r2"), "claude-code", "calls_disabled");
        let refreshed = approvals.view("p", "claude-code").unwrap();
        assert!(refreshed["prompt_revision"].as_u64().unwrap() > revision);
        assert_eq!(
            approvals.decide("p", Decision::Once, Some(&presented)),
            Some(vec!["codex".to_owned()])
        );
        assert_eq!(
            approvals.refused("p", &request("r1"), "codex", "calls_disabled"),
            Gate::Approved
        );
        assert_eq!(
            approvals.refused("p", &request("r2"), "claude-code", "calls_disabled"),
            Gate::Pending,
            "the late request did not inherit the once"
        );
        let after = approvals.view("p", "claude-code").unwrap();
        assert_eq!(after["requests"], 1);
        assert_eq!(after["items"][0]["agent"], "claude-code");
        // A stale presented set (nothing it names still waits) decides nothing.
        assert_eq!(
            approvals.decide("p", Decision::Once, Some(&presented)),
            None
        );
        assert_eq!(
            approvals.refused("p", &request("r2"), "claude-code", "calls_disabled"),
            Gate::Pending
        );
    }

    #[test]
    fn t10_expired_prompts_and_decisions_are_not_actionable() {
        let approvals = Approvals::default();
        approvals.refused("p", &request("r1"), "codex", "calls_disabled");
        let presented: Vec<String> = approvals.view("p", "codex").unwrap()["request_ids"]
            .as_array()
            .unwrap()
            .iter()
            .map(|id| id.as_str().unwrap().to_owned())
            .collect();
        {
            let mut parents = approvals.parents.lock();
            let entry = parents.get_mut("p").unwrap();
            for waiting in entry.waiting.values_mut() {
                waiting.seen = Instant::now().checked_sub(WAITING_TTL).unwrap();
            }
        }
        assert!(
            approvals.view("p", "codex").is_none(),
            "an expired prompt disappears"
        );
        assert_eq!(
            approvals.decide("p", Decision::Once, Some(&presented)),
            None
        );
        approvals.refused("p", &request("r3"), "codex", "calls_disabled");
        approvals.decide("p", Decision::Once, None).unwrap();
        {
            let mut parents = approvals.parents.lock();
            let entry = parents.get_mut("p").unwrap();
            for decided in entry.decided.values_mut() {
                decided.at = Instant::now().checked_sub(DECIDED_TTL).unwrap();
            }
        }
        assert_eq!(
            approvals.refused("p", &request("r3"), "codex", "calls_disabled"),
            Gate::Pending,
            "a decision older than 30 minutes is not applied"
        );
    }

    #[test]
    fn preset_approval_is_isolated_from_policy_approval_and_carries_deferred_call() {
        let approvals = Approvals::default();
        let req = request("r-astra");
        // Policy approval (`calls_disabled`) for r-astra must NOT satisfy preset approval.
        assert_eq!(
            approvals.refused("p", &req, "codex", "calls_disabled"),
            Gate::Pending
        );
        approvals.decide("p", Decision::Once, None).unwrap();
        assert_eq!(
            approvals.refused("p", &req, "codex", "calls_disabled"),
            Gate::Approved
        );
        assert_eq!(approvals.check_preset("p", "r-astra", "astra-max"), None);

        // Now ask for Astra Max preset approval with a deferred MCP call.
        let deferred = DeferredCall {
            approval_id: String::new(),
            requested: "codex".into(),
            request: req.clone(),
            preset: Some("astra-max".into()),
            origin: CallOrigin::Mcp {
                action: "review.start".into(),
                operation: "r-astra".into(),
            },
        };
        let (gate, apr_id) =
            approvals.refused_preset("p", &req, "codex", "astra-max", Some(deferred));
        assert_eq!(gate, Gate::Pending);
        let apr_id = apr_id.expect("approval id");
        assert!(approvals.active_parents().contains(&"p".to_owned()));
        let view = approvals.view("p", "claude-code").unwrap();
        assert_eq!(view["reason"], PRESET_APPROVAL_REASON);
        assert_eq!(view["items"][0]["preset"], "astra-max");
        assert!(view["ttl_ms"].as_u64().unwrap() > WAITING_TTL.as_millis() as u64);

        // Even if an older client sends Decision::Session, preset approvals never widen policy_agents.
        let batch = approvals
            .decide_batch("p", Decision::Session, Some(std::slice::from_ref(&apr_id)))
            .unwrap();
        assert!(batch.policy_agents.is_empty());
        assert_eq!(batch.deferred.len(), 1);
        assert_eq!(batch.deferred[0].approval_id, apr_id);
        assert_eq!(batch.deferred[0].preset.as_deref(), Some("astra-max"));
        assert!(approvals.active_parents().is_empty());

        // Check returns Approved for astra-max (not for a different preset).
        assert_eq!(
            approvals.check_preset("p", "r-astra", "astra-max"),
            Some(Gate::Approved)
        );
        assert_eq!(approvals.check_preset("p", "r-astra", "fable-max"), None);
        // Consuming admission returns the preset approval id and clears both scopes.
        assert_eq!(
            approvals.admitted("p", "r-astra").as_deref(),
            Some(apr_id.as_str())
        );
        assert_eq!(approvals.check_preset("p", "r-astra", "astra-max"), None);
    }

    // ---- Store-backed approvals (chg-0hf36e) ----

    use crate::store::{
        ApprovalDecision as Durable, ApprovalDecisionInput, ApprovalNoticeInput, ApprovalState,
        DecideApprovalOutcome, DeferredDispatchState, ManagedCallApproval, NoticeDeliveryState,
        PolicyApplyState, Store,
    };
    use durable::Decided;
    use launch::Launch;
    use std::sync::Arc;
    use std::sync::atomic::{AtomicUsize, Ordering};

    const PARENT: &str = "parent";

    struct DurableFixture {
        inner: crate::server::capability_exposure::test_support::Fixture,
        _stop: tokio::sync::watch::Sender<bool>,
        _writer: tokio::task::JoinHandle<()>,
    }

    impl std::ops::Deref for DurableFixture {
        type Target = crate::server::capability_exposure::test_support::Fixture;
        fn deref(&self) -> &Self::Target {
            &self.inner
        }
    }

    impl Drop for DurableFixture {
        fn drop(&mut self) {
            let _ = self._stop.send(true);
            self._writer.abort();
        }
    }

    async fn durable_fixture() -> DurableFixture {
        let mut fixture = crate::server::peer_notices::tests::fixture().await;
        fixture.add(PARENT, "claude-code", false).await;
        let (_stop, _writer) = crate::server::peer_notices::tests::attach_store_hub(&mut fixture);
        DurableFixture {
            inner: fixture,
            _stop,
            _writer,
        }
    }

    fn store(state: &crate::server::AppState) -> &Store {
        state.store.as_ref().unwrap()
    }

    fn meta(state: &crate::server::AppState) -> crate::core::SessionMeta {
        state.hub.session_info(PARENT).unwrap().meta
    }

    /// A Controller restart loses the projection; only the Store remains.
    fn forget_projection(state: &crate::server::AppState) {
        state.managed_calls.approvals.parents.lock().clear();
    }

    async fn row(state: &crate::server::AppState, id: &str) -> ManagedCallApproval {
        store(state)
            .managed_call_approval(PARENT, id)
            .await
            .unwrap()
            .unwrap()
    }

    fn deferred(req: &Request) -> DeferredCall {
        DeferredCall {
            approval_id: String::new(),
            requested: "codex".into(),
            request: req.clone(),
            preset: Some("astra-max".into()),
            origin: CallOrigin::Mcp {
                action: "review.start".into(),
                operation: req.request_id.clone(),
            },
        }
    }

    async fn ask_preset(state: &crate::server::AppState, req: &Request) -> String {
        let asked = gate_preset(
            state,
            PARENT,
            req,
            ("codex", "codex"),
            "astra-max",
            Some(deferred(req)),
        )
        .await
        .unwrap();
        assert_eq!(asked.0, Gate::Pending);
        asked.1.unwrap()
    }

    /// The decision commits and the Controller stops before acting on it.
    async fn decide_then_crash(state: &crate::server::AppState, id: &str, decision: Durable) {
        let input = ApprovalDecisionInput {
            approval_id: id.to_owned(),
            decision,
            decline_notice: (decision == Durable::Decline).then(|| ApprovalNoticeInput {
                notice_text: "declined".into(),
                clear_generation: 0,
            }),
        };
        let outcome = store(state)
            .decide_approval_batch(PARENT, &[input], 30 * 60 * 1000, durable::now_ms())
            .await
            .unwrap();
        assert!(
            matches!(outcome, DecideApprovalOutcome::Decided { decided, .. } if decided.len() == 1)
        );
    }

    async fn insert_call(store: &Store, call_id: &str, request_id: &str) {
        store
            .execute_for_test(&format!(
                "INSERT INTO managed_agent_calls (call_id, parent_session_id, request_id, \
                 request_document, child_session_id, state, revision, document, document_sha256) \
                 VALUES ('{call_id}', '{PARENT}', '{request_id}', '{{}}', 'child-{call_id}', \
                 'running', 1, '{{}}', 'sha')"
            ))
            .await
            .unwrap();
    }

    async fn never_dispatch(
        _: Arc<crate::server::AppState>,
        _: crate::core::SessionMeta,
        _: DeferredCall,
    ) -> Value {
        panic!("nothing may launch here")
    }

    #[tokio::test]
    async fn an_approval_without_a_store_is_not_reported_pending() {
        let mut fixture = crate::server::peer_notices::tests::fixture().await;
        let state = Arc::get_mut(&mut fixture.state).unwrap();
        state.store = None;
        let req = request("no-store");
        let refusal = gate_preset(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            "astra-max",
            Some(deferred(&req)),
        )
        .await
        .unwrap_err();
        assert_eq!(refusal["error"]["reason"], "ledger_unavailable");
        assert_eq!(refusal["error"]["admission"], "not_submitted");
        assert_eq!(state.managed_calls.approvals.waiting_count(PARENT), 0);
    }

    #[tokio::test]
    async fn an_approval_over_capacity_is_not_reported_pending() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        for i in 0..MAX_WAITING {
            ask_preset(state, &request(&format!("waiting-{i}"))).await;
        }
        let refusal = gate_policy(
            state,
            PARENT,
            &request("overflow"),
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap_err();
        assert_eq!(refusal["error"]["reason"], "approval_queue_full");
        assert_eq!(refusal["error"]["admission"], "not_submitted");
        assert_eq!(
            state.managed_calls.approvals.waiting_count(PARENT),
            MAX_WAITING
        );
    }

    #[tokio::test]
    async fn pending_approval_survives_restart() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let req = request("r-restart");
        let (gate, id) = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(gate, Gate::Pending);
        let id = id.unwrap();
        let before = state
            .managed_calls
            .approvals
            .view(PARENT, "claude-code")
            .unwrap();
        assert_eq!(before["request_ids"], json!([id]));

        forget_projection(state);
        assert!(
            state
                .managed_calls
                .approvals
                .view(PARENT, "claude-code")
                .is_none()
        );
        let launched = recovery::recover(state, store(state), never_dispatch).await;
        assert!(launched.is_empty());
        let after = state
            .managed_calls
            .approvals
            .view(PARENT, "claude-code")
            .expect("the waiting prompt is restored");
        assert_eq!(
            after["request_ids"],
            json!([id]),
            "the approval id is stable"
        );
        assert!(after["prompt_revision"].as_u64() >= before["prompt_revision"].as_u64());
        // The agent's retry joins the same instance instead of asking anew.
        let retried = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(retried, (Gate::Pending, Some(id.clone())));

        let presented = [id.clone()];
        assert!(matches!(
            decide(state, &meta(state), Decision::Once, Some(&presented)).await,
            Decided::Applied
        ));
        // A decision also survives a restart before the call is admitted.
        forget_projection(state);
        recovery::recover(state, store(state), never_dispatch).await;
        let approved = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(approved, (Gate::Approved, Some(id.clone())));
        assert_eq!(
            note_admitted(state, PARENT, "r-restart", &["wrong-fp"]),
            None
        );
        let fp = fingerprint("codex", None, &req);
        assert_eq!(
            note_admitted(state, PARENT, "r-restart", &[fp.as_str()]),
            Some(id.clone())
        );
        for _ in 0..200 {
            if row(state, &id).await.state == ApprovalState::Admitted {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(row(state, &id).await.state, ApprovalState::Admitted);
        // Admission consumed the once-approval.
        let again = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(again.0, Gate::Pending);
        assert_ne!(again.1, Some(id));
    }

    #[tokio::test]
    async fn approval_fingerprint_rejects_mutated_retry_and_recovers_session_policy() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let req = request("r-fp");
        let (_, id) = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        let id = id.unwrap();

        // Mutated inputs under the same request id never join or inherit.
        let mut instruction = req.clone();
        instruction.instruction = "Review something else".into();
        let mut schema = req.clone();
        schema.output = crate::managed_calls::OutputFormat::JsonSchema {
            schema: json!({"type": "object", "properties": {"x": {"type": "string"}}}),
        };
        for mutated in [&instruction, &schema] {
            let (gate, conflicting) = gate_policy(
                state,
                PARENT,
                mutated,
                ("codex", "codex"),
                None,
                "calls_disabled",
            )
            .await
            .unwrap();
            assert_eq!(gate, Gate::Conflict);
            assert_eq!(conflicting.as_deref(), Some(id.as_str()));
        }
        let (gate, _) = gate_policy(
            state,
            PARENT,
            &req,
            ("claude-code", "claude-code"),
            None,
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(
            gate,
            Gate::Conflict,
            "another target agent is another input"
        );
        let (gate, _) = gate_policy(
            state,
            PARENT,
            &req,
            ("codex", "codex"),
            Some("astra-max"),
            "calls_disabled",
        )
        .await
        .unwrap();
        assert_eq!(
            gate,
            Gate::Conflict,
            "another requested preset is another input"
        );
        assert_eq!(conflict(Some(&id))["error"]["code"], CONFLICT_CODE);
        assert_eq!(conflict(Some(&id))["error"]["admission"], "not_submitted");
        // Only the transient notify label and the internal Auto-review
        // schema flip are not authorization inputs.
        let mut notify = req.clone();
        ensure_approval_notice(&mut notify);
        assert_eq!(
            fingerprint("codex", None, &notify),
            fingerprint("codex", None, &req)
        );
        let mut auto_schema = req.clone();
        auto_schema.output = crate::managed_calls::OutputFormat::JsonSchema {
            schema: crate::managed_calls::review::output_schema(),
        };
        assert_eq!(
            fingerprint("auto", None, &auto_schema),
            fingerprint("auto", None, &req)
        );
        assert_ne!(
            fingerprint("codex", None, &auto_schema),
            fingerprint("codex", None, &req)
        );
        assert_ne!(
            fingerprint("auto", None, &schema),
            fingerprint("auto", None, &req)
        );

        // Allow for session commits, then the Controller dies before the
        // widened policy reaches the settings store.
        decide_then_crash(state, &id, Durable::Session).await;
        assert_eq!(
            row(state, &id).await.policy_apply_state,
            Some(PolicyApplyState::Pending)
        );
        assert_eq!(
            crate::server::agent_tools::session_override(state, PARENT)
                .calls
                .enabled,
            None
        );
        forget_projection(state);
        recovery::recover(state, store(state), never_dispatch).await;
        let calls = crate::server::agent_tools::effective(state, &meta(state)).calls;
        assert!(calls.enabled);
        assert!(calls.targets.iter().any(|target| target.agent == "codex"));
        assert_eq!(
            crate::server::agent_tools::session_override(state, PARENT)
                .calls
                .enabled,
            Some(true)
        );
        assert_eq!(
            row(state, &id).await.policy_apply_state,
            Some(PolicyApplyState::Applied)
        );
        // The original inputs hold the decision; a mutated retry still cannot.
        assert_eq!(
            gate_policy(
                state,
                PARENT,
                &req,
                ("codex", "codex"),
                None,
                "calls_disabled"
            )
            .await
            .unwrap()
            .0,
            Gate::Approved
        );
        assert_eq!(
            gate_policy(
                state,
                PARENT,
                &schema,
                ("codex", "codex"),
                None,
                "calls_disabled"
            )
            .await
            .unwrap()
            .0,
            Gate::Conflict
        );
        // Auto-routed policy gates fingerprint the submitted `auto` target
        // while persisting the concrete resolved target for `Decision::Session`.
        let auto_req = request("r-auto-policy");
        let (auto_gate, auto_id) = gate_policy(
            state,
            PARENT,
            &auto_req,
            ("auto", "codex"),
            None,
            "target_not_allowed",
        )
        .await
        .unwrap();
        assert_eq!(auto_gate, Gate::Pending);
        let auto_row = row(state, auto_id.as_deref().unwrap()).await;
        assert_eq!(
            auto_row.request_fingerprint,
            fingerprint("auto", None, &auto_req)
        );
        assert_eq!(auto_row.agent, "codex");
        // Consuming admission needs the exact instance and fingerprint.
        let store = store(state);
        assert!(
            !store
                .mark_approval_admitted(PARENT, &id, "other", durable::now_ms())
                .await
                .unwrap()
        );
        assert!(
            store
                .mark_approval_admitted(
                    PARENT,
                    &id,
                    &fingerprint("codex", None, &req),
                    durable::now_ms()
                )
                .await
                .unwrap()
        );
    }

    #[tokio::test]
    async fn a_session_approval_stays_valid_until_its_policy_is_stored() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let req = request("pending-policy");
        let ask = || {
            gate_policy(
                state,
                PARENT,
                &req,
                ("codex", "codex"),
                None,
                "calls_disabled",
            )
        };
        let (gate, id) = ask().await.unwrap();
        assert_eq!(gate, Gate::Pending);
        let id = id.unwrap();
        decide_then_crash(state, &id, Durable::Session).await;
        store(state)
            .execute_for_test(
                "UPDATE managed_call_approvals SET created_at_ms=1, decided_at_ms=1, expires_at_ms=2",
            )
            .await
            .unwrap();
        forget_projection(state);
        store(state)
            .expire_approvals(durable::now_ms())
            .await
            .unwrap();
        assert_eq!(
            row(state, &id).await.policy_apply_state,
            Some(PolicyApplyState::Pending)
        );
        assert_eq!(ask().await.unwrap(), (Gate::Approved, Some(id.clone())));
        recovery::recover(state, store(state), never_dispatch).await;
        assert_eq!(
            row(state, &id).await.policy_apply_state,
            Some(PolicyApplyState::Applied)
        );
        store(state)
            .expire_approvals(durable::now_ms())
            .await
            .unwrap();
        assert_eq!(row(state, &id).await.state, ApprovalState::Expired);
    }

    #[tokio::test]
    async fn pause_auto_delete_retained_approvals_are_history_only() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let store = store(state);
        let mut ids = Vec::new();
        for name in ["undecided", "decided"] {
            let (gate, id) = gate_preset(
                state,
                PARENT,
                &request(name),
                ("codex", "codex"),
                "astra-max",
                None,
            )
            .await
            .unwrap();
            assert_eq!(gate, Gate::Pending);
            ids.push(id.unwrap());
        }
        decide_then_crash(state, &ids[1], Durable::Once).await;
        store.execute_for_test("UPDATE managed_call_approvals SET created_at_ms=1, decided_at_ms=CASE WHEN state='decided' THEN 1 END, expires_at_ms=2, updated_at_ms=1").await.unwrap();
        let approvals = &state.managed_calls.approvals;
        assert_eq!(
            approvals.project_decided(&row(state, &ids[1]).await),
            Gate::Declined
        );
        store.expire_approvals(durable::now_ms()).await.unwrap();
        let cutoff = durable::now_ms() - 7 * 86_400_000;
        store
            .execute_for_test(&format!(
                "UPDATE managed_call_approvals SET updated_at_ms={}",
                cutoff - 1
            ))
            .await
            .unwrap();
        forget_projection(state);
        assert!(
            recovery::recover(state, store, never_dispatch)
                .await
                .is_empty()
        );
        assert!(
            recovery::sweep(state, store, never_dispatch)
                .await
                .is_empty()
        );
        assert_eq!(store.retained_terminal_approvals(cutoff).await.unwrap(), 2);
        for (name, id) in ["undecided", "decided"].into_iter().zip(ids) {
            let saved = row(state, &id).await;
            assert_eq!(saved.state, ApprovalState::Expired);
            assert_eq!(approvals.project_decided(&saved), Gate::Declined);
            let (gate, next) = gate_preset(
                state,
                PARENT,
                &request(name),
                ("codex", "codex"),
                "astra-max",
                None,
            )
            .await
            .unwrap();
            assert_eq!(gate, Gate::Pending);
            assert_ne!(next.unwrap(), id);
        }
    }

    #[tokio::test]
    async fn pre_admission_deferred_call_recovers_idempotently_beyond_ttl() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let store = store(state).clone();
        let first = request("r-deferred");
        let second = request("r-replayed");
        let first_id = ask_preset(state, &first).await;
        let second_id = ask_preset(state, &second).await;
        decide_then_crash(state, &first_id, Durable::Once).await;
        decide_then_crash(state, &second_id, Durable::Once).await;
        // The Controller stays down far beyond the 30 minute decided TTL.
        store
            .execute_for_test(
                "UPDATE managed_call_approvals SET expires_at_ms = 1, decided_at_ms = 1, \
                 created_at_ms = 1, updated_at_ms = 1",
            )
            .await
            .unwrap();
        store.expire_approvals(durable::now_ms()).await.unwrap();
        for id in [&first_id, &second_id] {
            let pending = row(state, id).await;
            assert_eq!(pending.state, ApprovalState::Decided);
            assert_eq!(
                pending.deferred_dispatch_state,
                Some(DeferredDispatchState::Pending)
            );
        }
        forget_projection(state);

        let starts = Arc::new(AtomicUsize::new(0));
        // The managed-call ledger deduplicates on (parent, request_id).
        let admitted = Arc::new(parking_lot::Mutex::new(HashSet::<String>::new()));
        let dispatch = |state: Arc<crate::server::AppState>,
                        _: crate::core::SessionMeta,
                        call: DeferredCall| {
            let starts = Arc::clone(&starts);
            let admitted = Arc::clone(&admitted);
            async move {
                // The restored authorization admits exactly this call.
                assert_eq!(
                    state.managed_calls.approvals.check_preset(
                        PARENT,
                        &call.request.request_id,
                        "astra-max"
                    ),
                    Some(Gate::Approved)
                );
                assert_eq!(
                    check_preset_durable(
                        &state,
                        PARENT,
                        &call.request,
                        &call.requested,
                        "astra-max"
                    )
                    .await
                    .unwrap(),
                    Some(Gate::Approved)
                );
                assert_eq!(
                    call.request.labels.get("notify").map(String::as_str),
                    Some("parent")
                );
                let rid = call.request.request_id.clone();
                let call_id = format!("call-{rid}");
                let exists = !admitted.lock().insert(rid.clone());
                if !exists {
                    starts.fetch_add(1, Ordering::SeqCst);
                    insert_call(state.store.as_ref().unwrap(), &call_id, &rid).await;
                }
                // The replayed request crashed after admission, before settling.
                if rid == "r-replayed" && !exists {
                    return json!({"schema":1,"state":"error",
                        "error":{"code":"capacity","admission":"not_submitted","retryable":true}});
                }
                json!({"schema":1,"state":"running","call_id":call_id,"request_id":rid})
            }
        };
        let mut launched = recovery::recover(state, &store, &dispatch).await;
        launched.sort_by(|a, b| a.0.cmp(&b.0));
        let mut expected = vec![
            (
                first_id.clone(),
                Launch::Dispatched("call-r-deferred".into()),
            ),
            (second_id.clone(), Launch::Retry),
        ];
        expected.sort_by(|a, b| a.0.cmp(&b.0));
        assert_eq!(launched, expected);
        assert_eq!(
            row(state, &second_id).await.deferred_dispatch_state,
            Some(DeferredDispatchState::Pending)
        );
        // The next sweep (or restart) replays the admitted call idempotently.
        let swept = recovery::sweep(state, &store, &dispatch).await;
        assert_eq!(
            swept,
            [(
                second_id.clone(),
                Launch::Dispatched("call-r-replayed".into())
            )]
        );
        assert_eq!(starts.load(Ordering::SeqCst), 2, "each call started once");
        for (id, call) in [
            (&first_id, "call-r-deferred"),
            (&second_id, "call-r-replayed"),
        ] {
            let settled = row(state, id).await;
            assert_eq!(settled.state, ApprovalState::Admitted);
            assert_eq!(
                settled.deferred_dispatch_state,
                Some(DeferredDispatchState::Dispatched)
            );
            assert_eq!(settled.deferred_call_id.as_deref(), Some(call));
        }
        forget_projection(state);
        assert!(
            recovery::recover(state, &store, never_dispatch)
                .await
                .is_empty()
        );
        assert_eq!(
            state
                .managed_calls
                .approvals
                .check_preset(PARENT, "r-deferred", "astra-max"),
            None
        );
    }

    #[tokio::test]
    async fn approval_outcome_notice_is_durable() {
        let fixture = durable_fixture().await;
        let state = &fixture.state;
        let store = store(state).clone();
        let declined = request("r-declined");
        let failing = request("r-failing");
        let declined_id = ask_preset(state, &declined).await;
        let failing_id = ask_preset(state, &failing).await;

        // Declining a deferred call writes its notice in the decision.
        let presented = [declined_id.clone()];
        assert!(matches!(
            decide(state, &meta(state), Decision::Decline, Some(&presented)).await,
            Decided::Applied
        ));
        let cmid = format!("approval-notice:{declined_id}:declined");
        let notice = store.approval_notice(PARENT, &cmid).await.unwrap().unwrap();
        assert_eq!(notice.ledger.state, NoticeDeliveryState::Enqueued);
        assert!(
            notice
                .ledger
                .notice_text
                .contains("Owner declined astra-max approval for operation r-declined")
        );
        assert_eq!(
            row(state, &declined_id).await.deferred_dispatch_state,
            Some(DeferredDispatchState::Notified)
        );
        assert_eq!(
            state.hub.prompt_progress(PARENT, &cmid),
            crate::core::PromptProgress::Queued
        );
        assert_eq!(
            gate_preset(
                state,
                PARENT,
                &declined,
                ("codex", "codex"),
                "astra-max",
                None
            )
            .await
            .unwrap()
            .0,
            Gate::Declined
        );

        // An approved call whose start fails terminally is told once.
        decide_then_crash(state, &failing_id, Durable::Once).await;
        let pending = row(state, &failing_id).await;
        let refuse =
            |_: Arc<crate::server::AppState>, _: crate::core::SessionMeta, _: DeferredCall| async {
                json!({"schema":1,"state":"error",
                "error":{"code":"provider_unavailable","admission":"not_submitted"}})
            };
        assert_eq!(
            launch::launch(state, &store, &pending, refuse).await,
            Launch::Failed
        );
        assert_eq!(
            launch::launch(state, &store, &pending, refuse).await,
            Launch::Settled
        );
        let cmid = format!("approval-notice:{failing_id}:failed");
        let notice = store.approval_notice(PARENT, &cmid).await.unwrap().unwrap();
        assert_eq!(notice.ledger.state, NoticeDeliveryState::Enqueued);
        assert!(
            notice
                .ledger
                .notice_text
                .contains("could not start (provider_unavailable)")
        );
        assert_eq!(
            state.hub.prompt_progress(PARENT, &cmid),
            crate::core::PromptProgress::Queued
        );
        let settled = row(state, &failing_id).await;
        assert_eq!(
            settled.deferred_dispatch_state,
            Some(DeferredDispatchState::Notified)
        );
        // Both outcome notices keep their approvals from being pruned.
        assert_eq!(store.prune_terminal_approvals(i64::MAX).await.unwrap(), 0);

        // A launch whose parent went to Trash is discarded without a notice.
        fixture.add("other", "claude-code", false).await;
        let trashed = request("r-trashed");
        let (_, trashed_id) = gate_preset(
            state,
            "other",
            &trashed,
            ("codex", "codex"),
            "astra-max",
            Some(deferred(&trashed)),
        )
        .await
        .unwrap();
        let trashed_id = trashed_id.unwrap();
        let input = ApprovalDecisionInput {
            approval_id: trashed_id.clone(),
            decision: Durable::Once,
            decline_notice: None,
        };
        store
            .decide_approval_batch("other", &[input], 30 * 60 * 1000, durable::now_ms())
            .await
            .unwrap();
        let pending = store
            .managed_call_approval("other", &trashed_id)
            .await
            .unwrap()
            .unwrap();
        state
            .hub
            .trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &["other".into()],
                1,
            )
            .unwrap();
        assert_eq!(
            launch::launch(state, &store, &pending, never_dispatch).await,
            Launch::Discarded
        );
        let discarded = store
            .managed_call_approval("other", &trashed_id)
            .await
            .unwrap()
            .unwrap();
        assert_eq!(
            discarded.deferred_dispatch_state,
            Some(DeferredDispatchState::Discarded)
        );
        assert!(
            store
                .approval_notice("other", &format!("approval-notice:{trashed_id}:failed"))
                .await
                .unwrap()
                .is_none()
        );
    }
}
