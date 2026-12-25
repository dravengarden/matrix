//! Controller-owned call ledger. Admission records intent; only a successful
//! claim owns dispatch, and neither a timeout nor reconnect grants a new claim.

use std::collections::HashMap;

use anyhow::{Result, ensure};

use super::{
    Conversation, Purpose, Request,
    lifecycle::{Placement, Record, State},
};
use crate::{model::SessionMeta, store::Store};

/// Active and completed review counts used for tier-aware and owner-turn round budgets.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ReviewRoundCounts {
    /// Total completed rounds on the continued child across all owner turns.
    pub child_total: u64,
    /// Active or completed non-reused rounds on the continued child for `purpose` in this turn.
    pub child_in_turn: u64,
    /// Active or completed non-reused rounds for `(purpose, review_task)` in this owner turn
    /// (including continuations whose original child call carried that task).
    pub task_in_turn: u64,
    /// Active or completed non-reused routine/undeclared rounds for `purpose` in this owner turn.
    pub routine_in_turn: u64,
    /// Active or completed non-reused rounds (any risk) for `purpose` in this owner turn.
    pub total_in_turn: u64,
    /// True when the latest completed review for this task/child in this turn returned a
    /// complete structured result with zero `critical` or `high` findings.
    pub last_structured_clean: bool,
}

/// Whether a completed standard review has a complete structured result with no
/// blocking (`critical` or `high`) findings, derived from finding severities
/// rather than trusting a model's `verdict` string alone. Text-only or
/// `incomplete` results return `false`.
fn is_clean_structured_review(record: &Record) -> bool {
    if record.state != State::Completed {
        return false;
    }
    let Some(structured) = record
        .result
        .as_ref()
        .and_then(|result| result.get("structured"))
        .and_then(serde_json::Value::as_object)
    else {
        return false;
    };
    if structured.get("review_complete") != Some(&serde_json::Value::Bool(true)) {
        return false;
    }
    let Some(verdict) = structured
        .get("verdict")
        .and_then(serde_json::Value::as_str)
    else {
        return false;
    };
    if !matches!(verdict, "approve" | "needs-attention") {
        return false;
    }
    let Some(findings) = structured
        .get("findings")
        .and_then(serde_json::Value::as_array)
    else {
        return false;
    };
    !findings.iter().any(|finding| {
        finding
            .get("severity")
            .and_then(serde_json::Value::as_str)
            .is_some_and(|severity| {
                severity.eq_ignore_ascii_case("critical") || severity.eq_ignore_ascii_case("high")
            })
    })
}

/// What a request is before anything is stored.
#[allow(clippy::large_enum_variant)]
pub enum NewCall {
    /// An earlier request with this ID has this call.
    Known(Record),
    New(Record),
}

/// The parent's policy decision recorded with an admitted call.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Choice {
    pub preset: Option<String>,
    /// `explicit` or `auto`.
    pub selection: &'static str,
    /// The `(version, digest)` a fresh call's preset was chosen on. Claim
    /// refuses to pin another one, so the admitted values are the executed
    /// values; the call is resubmitted instead.
    pub generation: Option<(String, String)>,
    /// The owner turn the call counts against (`OWNER_TURN_NONE` when the
    /// session has no owner prompt); `None` records no turn.
    pub owner_turn: Option<i64>,
}

/// The owner turn of a session that has had no prompt from a person.
pub const OWNER_TURN_NONE: i64 = -1;

impl Choice {
    #[must_use]
    pub fn explicit() -> Self {
        Self {
            preset: None,
            selection: "explicit",
            generation: None,
            owner_turn: None,
        }
    }
}

pub struct Ledger {
    store: Store,
    placement: Placement,
    runtime_machine_id: String,
}

impl Ledger {
    /// The parent's own Agent runtime Machine.
    pub fn runtime_machine_id(&self) -> &str {
        &self.runtime_machine_id
    }

    /// Caller must first authorize the product principal or Machine grant. The
    /// session comes from Hub, never a CLI-supplied parent or filesystem path.
    pub fn for_parent(store: Store, service: &str, parent: &SessionMeta) -> Result<Self> {
        Ok(Self {
            store,
            placement: resolve_placement(service, parent)?,
            runtime_machine_id: parent.machine_id.clone(),
        })
    }

    pub fn placement(&self) -> &Placement {
        &self.placement
    }

    pub async fn inspect(&self, call: &str) -> Result<Option<Record>> {
        self.store
            .managed_call(&self.placement.parent_session_id, call)
            .await
    }

    pub async fn observe(&self, request: &str) -> Result<Option<Record>> {
        self.store
            .managed_call_request(&self.placement.parent_session_id, request)
            .await
    }

    /// The latest call on one of this parent's children.
    pub async fn child(&self, child: &str) -> Result<Option<Record>> {
        self.store
            .managed_child(&self.placement.parent_session_id, child)
            .await
    }

    /// The original (first admitted) call on one of this parent's children.
    pub async fn child_origin(&self, child: &str) -> Result<Option<Record>> {
        self.store
            .managed_child_first(&self.placement.parent_session_id, child)
            .await
    }

    /// How many rounds one of this parent's children has completed.
    pub async fn child_rounds(&self, child: &str) -> Result<u64> {
        self.store
            .managed_child_rounds(&self.placement.parent_session_id, child)
            .await
    }

    /// Active and completed review round counts for tier-aware and owner-turn budgets.
    /// Separates `design_review` from `review` by `purpose`, ignores failed/cancelled
    /// calls and zero-cost exact-input reuse, resolves task attribution across turns
    /// from each child's original call, and records whether the latest completed
    /// structured result for the task/child had zero `critical`/`high` findings.
    pub async fn review_round_counts(
        &self,
        owner_turn: i64,
        purpose: Purpose,
        task: Option<&str>,
        child: Option<&str>,
    ) -> Result<ReviewRoundCounts> {
        let records = self
            .store
            .managed_turn_reviews(&self.placement.parent_session_id, owner_turn)
            .await?;
        let child_total = match child {
            Some(child) => self.child_rounds(child).await?,
            None => 0,
        };
        let mut origin_tasks: HashMap<String, Option<String>> = HashMap::new();
        let mut counts = ReviewRoundCounts {
            child_total,
            ..ReviewRoundCounts::default()
        };
        for record in &records {
            if record.purpose != purpose {
                continue;
            }
            let same_child = child.is_some_and(|id| record.child_session_id == id);
            if same_child {
                counts.child_in_turn += 1;
            }
            counts.total_in_turn += 1;
            let is_high = record
                .labels
                .get(super::review::RISK)
                .is_some_and(|risk| risk == "high");
            if !is_high {
                counts.routine_in_turn += 1;
            }
            let same_task = if let Some(target_task) = task {
                let record_task = match record.labels.get(super::review::TASK) {
                    Some(value) => Some(value.as_str()),
                    None => {
                        if !origin_tasks.contains_key(&record.child_session_id) {
                            let origin = self
                                .child_origin(&record.child_session_id)
                                .await?
                                .and_then(|first| first.labels.get(super::review::TASK).cloned());
                            origin_tasks.insert(record.child_session_id.clone(), origin);
                        }
                        origin_tasks
                            .get(&record.child_session_id)
                            .and_then(Option::as_deref)
                    }
                };
                record_task == Some(target_task)
            } else {
                false
            };
            if same_task {
                counts.task_in_turn += 1;
            }
            if record.state == State::Completed && (same_task || same_child) {
                counts.last_structured_clean = is_clean_structured_review(record);
            }
        }
        Ok(counts)
    }

    pub async fn list(&self, before: Option<&str>) -> Result<Vec<Record>> {
        self.store
            .managed_calls(&self.placement.parent_session_id, before)
            .await
    }

    /// Provider/profile readiness and immutable input capture are dispatcher
    /// responsibilities. No native effect occurs from this method.
    pub async fn admit(
        &self,
        provider: &str,
        request: &Request,
        call_id: &str,
        fresh_child_id: &str,
        choice: &Choice,
    ) -> Result<Record> {
        let new = self.new_call(provider, request, call_id, fresh_child_id, choice);
        match new.await? {
            NewCall::Known(original) => Ok(original),
            NewCall::New(record) => {
                self.store
                    .admit_managed_call_in_turn(&record, request, choice.owner_turn)
                    .await
            }
        }
    }

    /// The record that [`Self::admit`] stores, or the call that has this request ID
    /// already. Nothing is stored.
    pub async fn new_call(
        &self,
        provider: &str,
        request: &Request,
        call_id: &str,
        fresh_child_id: &str,
        choice: &Choice,
    ) -> Result<NewCall> {
        request.validate()?;
        if let Some(original) = self.observe(&request.request_id).await? {
            ensure!(
                original.request_digest == request.digest()
                    && original.provider == provider
                    && original.placement == self.placement,
                "managed call request conflict"
            );
            return Ok(NewCall::Known(original));
        }
        let (child, preset, selection, generation) = match &request.conversation {
            Conversation::Fresh {} => (
                fresh_child_id,
                choice.preset.clone(),
                Some(choice.selection.to_owned()),
                choice.generation.clone(),
            ),
            Conversation::Continue { child_session_id } => {
                let previous = self
                    .store
                    .managed_child(&self.placement.parent_session_id, child_session_id)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("managed child not owned by parent"))?;
                ensure!(
                    previous.state.terminal()
                        && previous.summary().reused_from.is_none()
                        && previous.provider == provider
                        && previous.placement.same_location(&self.placement)
                        && previous.access == request.access
                        && previous.purpose.profile() == request.purpose.profile()
                        // Analysis shares the read-only profile but not the
                        // reviewer allowlist. Keeping every round of a child on
                        // the same side means its latest call shows how it was
                        // created: a review continues only a review child.
                        && request.purpose.is_review() == previous.purpose.is_review(),
                    "managed child unavailable or incompatible"
                );
                // A new Tools default must not replace the original model on
                // continuation, including recovery after an unconfirmed start.
                (
                    child_session_id.as_str(),
                    previous.preset,
                    previous.selection,
                    None,
                )
            }
        };
        let now = chrono::Utc::now().timestamp_millis();
        Ok(NewCall::New(Record {
            schema: 1,
            call_id: call_id.into(),
            request_id: request.request_id.clone(),
            request_digest: request.digest(),
            provider: provider.into(),
            purpose: request.purpose,
            access: request.access,
            labels: request.labels.clone(),
            placement: self.placement.clone(),
            child_session_id: child.into(),
            state: State::Queued,
            revision: 1,
            created_at_ms: now,
            updated_at_ms: now,
            started_at_ms: None,
            finished_at_ms: None,
            configuration: None,
            provider_account_id: None,
            input_revision: None,
            result: None,
            // The child's own runtime is chosen when the call is claimed; a
            // fresh call records the generation its preset was chosen on.
            runtime_machine_id: None,
            provider_version: generation.as_ref().map(|(version, _)| version.clone()),
            provider_generation_digest: generation.map(|(_, digest)| digest),
            child_cursor: None,
            input_files: Vec::new(),
            cancel_requested_at_ms: None,
            error: None,
            preset,
            selection,
        }))
    }

    /// Only one claimant receives the original request. Losing a response after
    /// this CAS leaves Starting, which is observable but never claimable again.
    /// The exact child Provider generation is pinned in the same transition.
    pub async fn claim(
        &self,
        call: &str,
        runtime_machine_id: &str,
        provider_version: &str,
        provider_generation_digest: &str,
    ) -> Result<Option<(Record, Request)>> {
        let Some(previous) = self.inspect(call).await? else {
            return Ok(None);
        };
        if previous.state != State::Queued
            || !previous.placement.same_location(&self.placement)
            || previous.cancel_requested_at_ms.is_some()
        {
            return Ok(None);
        }
        let input = self
            .store
            .managed_call_input(&self.placement.parent_session_id, call)
            .await?
            .ok_or_else(|| anyhow::anyhow!("managed call input missing"))?;
        let mut next = previous.clone();
        next.state = State::Starting;
        next.revision += 1;
        next.updated_at_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(previous.updated_at_ms);
        next.runtime_machine_id = Some(runtime_machine_id.into());
        next.provider_version = Some(provider_version.into());
        next.provider_generation_digest = Some(provider_generation_digest.into());
        if self.store.advance_managed_call(&previous, &next).await? {
            Ok(Some((next, input)))
        } else {
            Ok(None)
        }
    }

    /// The adapter must prove each observation. This method checks durable
    /// ownership and CAS; it cannot manufacture native completion evidence.
    pub async fn advance(&self, previous: &Record, next: &Record) -> Result<bool> {
        ensure!(
            previous.placement == self.placement,
            "managed call scope changed"
        );
        self.store.advance_managed_call(previous, next).await
    }
}

pub(super) fn resolve_placement(service: &str, parent: &SessionMeta) -> Result<Placement> {
    ensure!(!parent.closing, "parent is closing");
    parent
        .require_runtime_launch()
        .map_err(anyhow::Error::msg)?;
    let (machine_id, workspace_id, cwd) = match &parent.execution_binding {
        Some(record) if record.colocated().is_some() => {
            let binding = record
                .colocated()
                .ok_or_else(|| anyhow::anyhow!("invalid colocated execution binding"))?;
            ensure!(
                binding.accepts_launch(
                    &parent.provider,
                    &parent.id,
                    &parent.provider_account_id,
                    &parent.cwd,
                ) && binding.pending.machine_id == parent.machine_id,
                "colocated execution binding does not match parent session"
            );
            (
                binding.pending.machine_id,
                binding.workspace.id,
                binding.workspace.cwd,
            )
        }
        Some(record) => {
            let binding = record
                .for_runtime(&parent.machine_id, &parent.cwd)
                .map_err(anyhow::Error::msg)?;
            (
                binding.environment.machine_id,
                binding.workspace.id,
                binding.workspace.cwd,
            )
        }
        None => (
            parent.machine_id.clone(),
            parent
                .workspace_id
                .clone()
                .ok_or_else(|| anyhow::anyhow!("parent has no registered workspace"))?,
            parent.cwd.clone(),
        ),
    };
    ensure!(
        machine_id != "local",
        "managed calls require an enrolled Machine"
    );
    // Status, title and token usage are deliberately absent: ordinary UI updates
    // cannot change authority. The native conversation id is also absent: it
    // materializes after session/new and is not the Cowboy parent's identity.
    // Owner, Provider generation and execution binding still fence authority.
    // The binding is an opaque JSONB record whose key order changes when the
    // parent is reloaded from PostgreSQL; hash it canonically.
    let identity = serde_json::json!({
        "service":service,"parent":parent.id,"owner":parent.owner_user_id,
        "runtime":parent.machine_id,"cwd":parent.cwd,"workspace":parent.workspace_id,
        "provider":parent.provider,"generation":parent.provider_generation_digest,
        "binding":parent.execution_binding,
    });
    let placement = Placement {
        service_id: service.into(),
        parent_session_id: parent.id.clone(),
        parent_revision: super::canonical_digest(&identity),
        machine_id,
        workspace_id,
        cwd,
    };
    ensure!(placement.validate(), "invalid parent placement");
    Ok(placement)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn parent() -> SessionMeta {
        serde_json::from_value(json!({"id":"parent-1","provider":"claude-code",
            "machine_id":"hawk","workspace_id":"cowboy","cwd":"/tasks/cowboy",
            "title":"Parent","status":"running"}))
        .unwrap()
    }

    #[test]
    fn native_materialization_preserves_scope_but_owner_and_generation_changes_revoke_it() {
        let mut parent = parent();
        let original = resolve_placement("service-test", &parent).unwrap();
        parent.agent_session_id = Some("native-created-after-startup".into());
        assert_eq!(
            resolve_placement("service-test", &parent).unwrap(),
            original
        );
        parent.provider_generation_digest = "another-installed-generation".into();
        assert_ne!(
            resolve_placement("service-test", &parent).unwrap(),
            original
        );
        parent.provider_generation_digest.clear();
        parent.owner_user_id = Some("another-owner".into());
        assert_ne!(
            resolve_placement("service-test", &parent).unwrap(),
            original
        );
        parent.closing = true;
        assert!(resolve_placement("service-test", &parent).is_err());
    }

    #[test]
    fn remote_parent_uses_target_and_unknown_binding_never_falls_back_to_runtime() {
        let mut parent = parent();
        let local = resolve_placement("service-test", &parent).unwrap();
        assert_eq!(local.machine_id, "hawk");
        parent.machine_id = "ovh".into();
        parent.cwd = "/runtime/session".into();
        parent.provider_version = "1.0.0".into();
        parent.provider_generation_digest = "generation".into();
        let binding = crate::execution_environment::fixture();
        let mut behavior = crate::provider_behavior::legacy_behavior("claude-code");
        behavior.execution = Some(cowboy_provider_sdk::ExecutionBehavior::JsonrpcV1 {
            executor_digests: [binding.decode().unwrap().environment.executor_digest].into(),
        });
        parent.provider_behavior = Some(behavior);
        parent.execution_binding = Some(binding);
        let remote = resolve_placement("service-test", &parent).unwrap();
        assert_eq!(remote.machine_id, "hawk");
        assert_eq!(remote.cwd, "/tasks/cowboy");
        parent.title = "Renamed".into();
        assert_eq!(resolve_placement("service-test", &parent).unwrap(), remote);
        // A PostgreSQL JSONB reload reorders binding keys; authority is stable.
        let record = parent.execution_binding.as_ref().unwrap().record().clone();
        let reversed: serde_json::Map<_, _> = record
            .as_object()
            .unwrap()
            .iter()
            .rev()
            .map(|(key, value)| (key.clone(), value.clone()))
            .collect();
        assert_ne!(
            serde_json::to_string(&record).unwrap(),
            serde_json::to_string(&reversed).unwrap()
        );
        parent.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(reversed.into()),
        );
        assert_eq!(resolve_placement("service-test", &parent).unwrap(), remote);
        parent.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(json!({"schema":99})),
        );
        assert!(resolve_placement("service-test", &parent).is_err());
        parent.execution_binding = Some(
            crate::execution_environment::ExecutionBinding::from_record(serde_json::Value::Null),
        );
        assert!(resolve_placement("service-test", &parent).is_err());
    }

    #[test]
    fn colocated_parent_resolves_placement_only_when_finalized() {
        let pending: crate::execution_environment::ColocatedPendingV1 =
            serde_json::from_value(json!({
                "schema": 1,
                "phase": "colocated_pending_v1",
                "preparation_id": "prepare-1",
                "session_id": "parent-colocated",
                "machine_id": "hawk",
                "workspace_id": "columbus",
                "source_path": "/source/columbus",
                "account_id": "5f5f8e08-c104-4982-be58-717f0be79f01"
            }))
            .unwrap();
        let mut parent: SessionMeta = serde_json::from_value(json!({
            "id": "parent-colocated",
            "provider": "antigravity",
            "provider_version": "0.2.74",
            "provider_generation_digest": "sha256:gen",
            "provider_auth_generation": 13,
            "provider_account_id": "5f5f8e08-c104-4982-be58-717f0be79f01",
            "machine_id": "hawk",
            "workspace_id": "columbus",
            "workspace_source_path": "/source/columbus",
            "cwd": "/source/columbus",
            "title": "Colocated",
            "status": "running",
            "owner_user_id": "owner",
            "execution_binding": pending
        }))
        .unwrap();
        parent.provider_behavior = Some(crate::provider_behavior::legacy_behavior("antigravity"));
        assert!(resolve_placement("service-test", &parent).is_err());

        let finalized = pending
            .finalize(
                crate::execution_environment::WorkspaceLocation {
                    id: "columbus".into(),
                    worktree_id: "parent-colocated".into(),
                    source_path: "/source/columbus".into(),
                    cwd: "/worktrees/parent-colocated".into(),
                },
                "incarnation-1".into(),
            )
            .unwrap();
        parent.cwd = finalized.workspace.cwd.clone();
        parent.execution_binding =
            Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(&finalized).unwrap(),
            ));
        let placement = resolve_placement("service-test", &parent).unwrap();
        assert_eq!(placement.machine_id, "hawk");
        assert_eq!(placement.workspace_id, "columbus");
        assert_eq!(placement.cwd, "/worktrees/parent-colocated");
    }

    #[tokio::test]
    async fn a_review_cannot_continue_an_analysis_child() {
        // Analysis shares the read-only profile but never passed the reviewer
        // allowlist, so continuing it as a review would run its model unvetted.
        let root = std::env::temp_dir().join(format!(
            "cw-ledger-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let store = Store::connect("sqlite::memory:", root.clone())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let parent = parent();
        store.insert_session(&parent).await.unwrap();
        let ledger = Ledger::for_parent(store, "service-test", &parent).unwrap();
        let analysis = Request::parse(br#"{"schema":1,"request_id":"ask-1","purpose":"analysis","instruction":"Summarize","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#).unwrap();
        let luna = Choice {
            preset: Some("luna-6-max".into()),
            selection: "explicit",
            generation: None,
            owner_turn: None,
        };
        let first = ledger
            .admit("codex", &analysis, "call-1", "child-1", &luna)
            .await
            .unwrap();
        let started = ledger
            .claim(&first.call_id, "hawk", "1.0.0", "generation")
            .await
            .unwrap()
            .unwrap()
            .0;
        let mut done = started.clone();
        done.state = State::Failed;
        done.error = Some(super::super::lifecycle::CallError::new("cancelled", None));
        done.revision += 1;
        done.updated_at_ms += 1;
        done.finished_at_ms = Some(done.updated_at_ms);
        assert!(ledger.advance(&started, &done).await.unwrap());
        for (purpose, admitted) in [
            ("review", false),
            ("design_review", false),
            ("analysis", true),
        ] {
            let mut next = analysis.clone();
            next.request_id = format!("next-{purpose}");
            next.purpose = serde_json::from_value(serde_json::json!(purpose)).unwrap();
            next.conversation = Conversation::Continue {
                child_session_id: "child-1".into(),
            };
            let result = ledger
                .admit(
                    "codex",
                    &next,
                    &format!("call-{purpose}"),
                    "unused",
                    &Choice::explicit(),
                )
                .await;
            assert_eq!(result.is_ok(), admitted, "{purpose}");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn lost_launch_reply_never_grants_a_second_claim() {
        let root = std::env::temp_dir().join(format!(
            "cw-ledger-{}-{}",
            std::process::id(),
            rand::random::<u64>()
        ));
        let store = Store::connect("sqlite::memory:", root.clone())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let parent = parent();
        store.insert_session(&parent).await.unwrap();
        let ledger = Ledger::for_parent(store, "service-test", &parent).unwrap();
        let request = Request::parse(br#"{"schema":1,"request_id":"review-1","purpose":"review","instruction":"Review this round","context":{"scope":"current-worktree"},"access":"read-only","conversation":{"mode":"fresh"}}"#).unwrap();
        let first = ledger
            .admit(
                "codex",
                &request,
                "call-1",
                "child-1",
                &Choice {
                    preset: Some("astra-max".into()),
                    selection: "explicit",
                    generation: None,
                    owner_turn: None,
                },
            )
            .await
            .unwrap();
        let (a, b) = tokio::join!(
            ledger.claim(&first.call_id, "hawk", "1.0.0", "generation"),
            ledger.claim(&first.call_id, "hawk", "1.0.0", "generation")
        );
        assert_ne!(a.unwrap().is_some(), b.unwrap().is_some());
        assert!(
            ledger
                .claim(&first.call_id, "hawk", "1.0.0", "generation")
                .await
                .unwrap()
                .is_none()
        );
        let observed = ledger
            .admit(
                "codex",
                &request,
                "replacement-call",
                "replacement-child",
                &Choice::explicit(),
            )
            .await
            .unwrap();
        assert_eq!(observed.state, State::Starting);
        assert_eq!(observed.child_session_id, "child-1");
        let mut followup = request.clone();
        followup.request_id = "review-2".into();
        followup.conversation = Conversation::Continue {
            child_session_id: "child-1".into(),
        };
        assert!(
            ledger
                .admit("codex", &followup, "call-2", "unused", &Choice::explicit())
                .await
                .is_err()
        );
        let mut failed = observed.clone();
        failed.state = State::Failed;
        failed.error = Some(super::super::lifecycle::CallError::new(
            "configuration_unconfirmed",
            None,
        ));
        failed.revision += 1;
        failed.updated_at_ms += 1;
        failed.finished_at_ms = Some(failed.updated_at_ms);
        assert!(ledger.advance(&observed, &failed).await.unwrap());
        let continued = ledger
            .admit(
                "codex",
                &followup,
                "call-2",
                "unused",
                &Choice {
                    preset: Some("weaker-default".into()),
                    selection: "auto",
                    generation: None,
                    owner_turn: None,
                },
            )
            .await
            .unwrap();
        assert_eq!(continued.preset.as_deref(), Some("astra-max"));
        assert_eq!(continued.selection.as_deref(), Some("explicit"));
        assert_eq!(
            ledger.observe("review-2").await.unwrap().unwrap().preset,
            continued.preset
        );
        drop(ledger);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn review_round_counts_separates_purposes_ignores_reuse_and_links_continuations() {
        let root = std::env::temp_dir().join(format!(
            "cowboy-review-rounds-{}",
            chrono::Utc::now().timestamp_nanos_opt().unwrap()
        ));
        let store = Store::connect("sqlite::memory:", root.join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let parent: SessionMeta = serde_json::from_value(serde_json::json!({
            "id":"parent-1","provider":"codex","machine_id":"hawk",
            "workspace_id":"project","cwd":"/workspace","title":"Parent","origin":"api","status":"running"
        }))
        .unwrap();
        store.insert_session(&parent).await.unwrap();
        let ledger = Ledger::for_parent(store, "svc-1", &parent).unwrap();
        let base = "a".repeat(40);
        let turn_choice = |turn: i64| Choice {
            preset: Some("sol-6-2-max".into()),
            selection: "auto",
            generation: None,
            owner_turn: Some(turn),
        };
        async fn complete(ledger: &Ledger, record: Record, reused: bool) {
            let (starting, _) = ledger
                .claim(&record.call_id, "hawk", "1.0.0", "gen")
                .await
                .unwrap()
                .unwrap();
            let mut running = starting.clone();
            running.state = State::Running;
            running.revision += 1;
            running.updated_at_ms += 1;
            running.started_at_ms = Some(running.updated_at_ms);
            assert!(ledger.advance(&starting, &running).await.unwrap());
            let mut done = running.clone();
            done.state = State::Completed;
            done.revision += 1;
            done.updated_at_ms += 1;
            done.finished_at_ms = Some(done.updated_at_ms);
            done.input_revision = Some(format!("sha256:{}", "b".repeat(64)));
            done.result = Some(if reused {
                serde_json::json!({"text":"cached","reused_from":{"call_id":"call-1"}})
            } else {
                serde_json::json!({"text":"ok"})
            });
            assert!(ledger.advance(&running, &done).await.unwrap());
        }
        // Round 1: high-risk code review on task "t1" in turn 10.
        let r1 = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r1","purpose":"review","instruction":"review",
                "context":{"scope":"current-worktree","root":"/workspace"},"access":"read-only",
                "conversation":{"mode":"fresh"},
                "output":{"format":"json_schema","schema":super::super::review::output_schema()},
                "labels":{"review_task":"t1","review_base":base,"review_reuse":"true","review_risk":"high"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let rec1 = ledger
            .admit("codex", &r1, "call-1", "child-1", &turn_choice(10))
            .await
            .unwrap();
        complete(&ledger, rec1, false).await;
        // Round 2: continuation of child-1 (no review_task label on continuation).
        let r2 = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r2","purpose":"review","instruction":"round 2",
                "context":{"scope":"current-worktree"},"access":"read-only",
                "conversation":{"mode":"continue","child_session_id":"child-1"},
                "labels":{"review_risk":"high"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let rec2 = ledger
            .admit("codex", &r2, "call-2", "unused", &turn_choice(10))
            .await
            .unwrap();
        complete(&ledger, rec2, false).await;
        // Zero-cost reused call on task "t1" must NOT add to round counts.
        let r_reused = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r-reused","purpose":"review","instruction":"review",
                "context":{"scope":"current-worktree","root":"/workspace"},"access":"read-only",
                "conversation":{"mode":"fresh"},
                "output":{"format":"json_schema","schema":super::super::review::output_schema()},
                "labels":{"review_task":"t1","review_base":base,"review_reuse":"true","review_risk":"routine"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let rec_reused = ledger
            .admit(
                "codex",
                &r_reused,
                "call-reused",
                "child-reused",
                &turn_choice(10),
            )
            .await
            .unwrap();
        complete(&ledger, rec_reused, true).await;
        // Design review on the same task "t1" in turn 10 counts separately by purpose.
        let r_design = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r-design","purpose":"design_review","instruction":"plan",
                "context":{"scope":"current-worktree","root":"/workspace"},"access":"read-only",
                "conversation":{"mode":"fresh"},
                "output":{"format":"json_schema","schema":super::super::review::output_schema()},
                "labels":{"review_task":"t1","review_base":base,"review_reuse":"true","review_risk":"routine"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let rec_design = ledger
            .admit(
                "codex",
                &r_design,
                "call-design",
                "child-design",
                &turn_choice(10),
            )
            .await
            .unwrap();
        complete(&ledger, rec_design, false).await;

        let code_counts = ledger
            .review_round_counts(10, Purpose::Review, Some("t1"), Some("child-1"))
            .await
            .unwrap();
        assert_eq!(
            code_counts,
            ReviewRoundCounts {
                child_total: 2,
                child_in_turn: 2,
                task_in_turn: 2,
                routine_in_turn: 0,
                total_in_turn: 2,
                last_structured_clean: false,
            }
        );
        // Purpose-separated child_in_turn: design_review on child-1 in turn 10 starts at 0.
        let child_design_counts = ledger
            .review_round_counts(10, Purpose::DesignReview, Some("t1"), Some("child-1"))
            .await
            .unwrap();
        assert_eq!(
            child_design_counts,
            ReviewRoundCounts {
                child_total: 2,
                child_in_turn: 0,
                task_in_turn: 1,
                routine_in_turn: 1,
                total_in_turn: 1,
                last_structured_clean: false,
            }
        );
        // An active (in-flight queued) review counts immediately against the turn budget.
        let r_inflight = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r-inflight","purpose":"design_review","instruction":"plan",
                "context":{"scope":"current-worktree","root":"/workspace"},"access":"read-only",
                "conversation":{"mode":"fresh"},
                "output":{"format":"json_schema","schema":super::super::review::output_schema()},
                "labels":{"review_task":"t1","review_base":base,"review_reuse":"true","review_risk":"high"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let _rec_inflight = ledger
            .admit(
                "codex",
                &r_inflight,
                "call-inflight",
                "child-inflight",
                &turn_choice(10),
            )
            .await
            .unwrap();
        assert_eq!(
            ledger
                .review_round_counts(10, Purpose::DesignReview, Some("t1"), None)
                .await
                .unwrap()
                .task_in_turn,
            2
        );
        // A new owner turn resets in-turn counts while preserving child_total;
        // an unlabeled continuation in turn 20 still attributes back to task "t1" via child_origin.
        let next_turn = ledger
            .review_round_counts(20, Purpose::Review, Some("t1"), Some("child-1"))
            .await
            .unwrap();
        assert_eq!(
            next_turn,
            ReviewRoundCounts {
                child_total: 2,
                child_in_turn: 0,
                task_in_turn: 0,
                routine_in_turn: 0,
                total_in_turn: 0,
                last_structured_clean: false,
            }
        );
        let r3 = Request::parse(
            serde_json::json!({
                "schema":1,"request_id":"r3","purpose":"review","instruction":"turn 20 cont",
                "context":{"scope":"current-worktree"},"access":"read-only",
                "conversation":{"mode":"continue","child_session_id":"child-1"},
                "labels":{"review_risk":"high"}
            })
            .to_string()
            .as_bytes(),
        )
        .unwrap();
        let rec3 = ledger
            .admit("codex", &r3, "call-3", "unused", &turn_choice(20))
            .await
            .unwrap();
        // Complete with structured medium-only findings (even if verdict=needs-attention) => clean.
        let (s3, _) = ledger
            .claim(&rec3.call_id, "hawk", "1.0.0", "gen")
            .await
            .unwrap()
            .unwrap();
        let mut run3 = s3.clone();
        run3.state = State::Running;
        run3.revision += 1;
        run3.updated_at_ms += 1;
        run3.started_at_ms = Some(run3.updated_at_ms);
        assert!(ledger.advance(&s3, &run3).await.unwrap());
        let mut done3 = run3.clone();
        done3.state = State::Completed;
        done3.revision += 1;
        done3.updated_at_ms += 1;
        done3.finished_at_ms = Some(done3.updated_at_ms);
        done3.input_revision = Some(format!("sha256:{}", "c".repeat(64)));
        done3.result = Some(serde_json::json!({
            "text": "{}",
            "structured": {
                "review_complete": true,
                "verdict": "needs-attention",
                "summary": "minor nit only",
                "findings": [{"severity":"medium","title":"nit","body":"b","file":"a.rs","line_start":1,"line_end":1}]
            }
        }));
        assert!(ledger.advance(&run3, &done3).await.unwrap());
        let turn20 = ledger
            .review_round_counts(20, Purpose::Review, Some("t1"), None)
            .await
            .unwrap();
        assert_eq!(turn20.task_in_turn, 1);
        assert!(turn20.last_structured_clean);
        // Contradictory verdict=approve with a high finding is NOT clean.
        let mut fake_clean = done3.clone();
        fake_clean.result = Some(serde_json::json!({
            "text": "{}",
            "structured": {
                "review_complete": true,
                "verdict": "approve",
                "summary": "oops",
                "findings": [{"severity":"high","title":"bug","body":"b","file":"a.rs","line_start":1,"line_end":1}]
            }
        }));
        assert!(!is_clean_structured_review(&fake_clean));
        // Incomplete structured result is NOT clean.
        let mut incomplete = done3.clone();
        incomplete.result = Some(serde_json::json!({
            "text": "{}",
            "structured": {"review_complete": false, "verdict": "incomplete", "summary": "", "findings": []}
        }));
        assert!(!is_clean_structured_review(&incomplete));
        drop(ledger);
        let _ = std::fs::remove_dir_all(root);
    }
}
