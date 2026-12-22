//! New revisions, alone or for an edit of the Agent they are bound to.
use std::collections::BTreeMap;

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::{ActorState, INDEX, Ledger, Receipt, RevisionBody};
use crate::model::short_id::{mint_m, mint_s};
use crate::store::agents::PrivateRevision;
use crate::store::automations::{
    ApprovalStatus, AutomationRecord, AutomationRevisionRecord, AutomationState, BindingCopy,
    CallerMachinePlacement, PRIVATE_REVISIONS, StageRevisionInput, StageRevisionResult, bind,
};
use crate::store::reader_floor::AgentRevision;

/// What an answer from the Pack may hold. Its text is JSON inside JSON.
const MAX_BODY_BYTES: usize = 1_000_000;
const MAX_PRUNED: usize = 64;

/// The revision that replaces `head` once the Agent has changed.
pub struct Restage {
    pub head: String,
    pub input: StageRevisionInput,
}

/// The automations that follow an edit of an Agent.
pub struct Rebind<'a> {
    /// The Agent they are bound to now.
    pub source: &'a str,
    /// Those of them to stage again. None stands for all.
    pub selected: Option<&'a [String]>,
    /// All of them with their newest revisions, as the editor saw them.
    pub expected: Option<&'a BTreeMap<String, String>>,
}

/// The Agent a revision is bound to.
#[derive(Clone, Copy)]
struct Bound<'a> {
    id: &'a str,
    revision: i64,
    definition: &'a AgentRevision,
    /// The number for a private revision, if one is needed.
    private: i64,
}

fn no_nul(input: &StageRevisionInput) -> Result<()> {
    for (field, value) in [
        ("slug", &input.slug),
        ("title", &input.title),
        ("description", &input.description),
        ("canonical_config_json", &input.canonical_config_json),
        ("prompt_text", &input.prompt_text),
        ("context_files_json", &input.context_files_json),
        ("pinned_files_json", &input.pinned_files_json),
        ("execution_machine_id", &input.execution_machine_id),
        ("runtime_machine_id", &input.runtime_machine_id),
        ("workspace_id", &input.workspace_id),
        ("workspace_canonical_path", &input.workspace_canonical_path),
    ] {
        ensure!(
            !value.contains('\0'),
            "invalid_payload: field `{field}` contains forbidden NUL byte"
        );
    }
    Ok(())
}

fn same_place(caller: &CallerMachinePlacement, execution: &str, runtime: &str) -> Result<()> {
    ensure!(
        caller.execution_machine_id == execution && caller.runtime_machine_id == runtime,
        "cross_machine_denied: caller placement ({}/{}) does not match target ({execution}/{runtime})",
        caller.execution_machine_id,
        caller.runtime_machine_id
    );
    Ok(())
}

/// What a revision counts towards its owner's quota.
fn stored_bytes(input: &StageRevisionInput, binding: Option<&BindingCopy>) -> i64 {
    let texts = [
        &input.canonical_config_json,
        &input.prompt_text,
        &input.context_files_json,
        &input.pinned_files_json,
        &input.request_hash,
    ];
    let total = 512 + texts.iter().map(|text| text.len()).sum::<usize>();
    let total = i64::try_from(total).unwrap_or(i64::MAX);
    let binding = binding.map_or(0, |binding| binding.payload.len());
    total
        .max(input.bundle_bytes)
        .saturating_add(i64::try_from(binding).unwrap_or(i64::MAX))
}

fn new_automation(input: &StageRevisionInput) -> AutomationRecord {
    AutomationRecord {
        id: mint_s("auto"),
        owner_user_id: input.owner_user_id.clone(),
        slug: input.slug.clone(),
        title: input.title.clone(),
        description: input.description.clone(),
        state: AutomationState::PendingApproval,
        circuit_open_latched: false,
        active_revision_id: None,
        pending_revision_id: None,
        restage_reason: None,
        last_run_id: None,
        pause_epoch: 0,
        schedule_anchor_ms: None,
        last_scheduled_slot_ms: None,
        next_slot_at_ms: None,
        next_due_at_ms: None,
        consecutive_failures: 0,
        last_manual_run_at_ms: None,
        state_version: 0,
        state_digest: String::new(),
        created_at_ms: input.now_ms,
        updated_at_ms: input.now_ms,
        archived_at_ms: None,
    }
}

/// The record without its text, which goes to the body.
fn new_revision(
    id: String,
    automation: &str,
    input: &StageRevisionInput,
) -> AutomationRevisionRecord {
    AutomationRevisionRecord {
        id,
        automation_id: automation.to_owned(),
        owner_user_id: input.owner_user_id.clone(),
        revision_seq: 0,
        approval_status: ApprovalStatus::Pending,
        definition_digest: input.definition_digest.clone(),
        bundle_definition_digest: input.bundle_definition_digest.clone(),
        context_tree_digest: input.context_tree_digest.clone(),
        bundle_bytes: 0,
        canonical_config_json: String::new(),
        prompt_text: String::new(),
        context_files_json: String::new(),
        pinned_files_json: String::new(),
        execution_machine_id: input.execution_machine_id.clone(),
        execution_machine_fingerprint: input.execution_machine_fingerprint.clone(),
        runtime_machine_id: input.runtime_machine_id.clone(),
        runtime_machine_fingerprint: input.runtime_machine_fingerprint.clone(),
        workspace_id: input.workspace_id.clone(),
        workspace_canonical_path: input.workspace_canonical_path.clone(),
        pinned_runtime_id: input.pinned_runtime_id.clone(),
        pinned_exec_sha256: input.pinned_exec_sha256.clone(),
        execution_profile: input.execution_profile.clone(),
        provider_id: input.provider_id.clone(),
        provider_account_id: input.provider_account_id.clone(),
        staged_by_session_id: input.staged_by_session_id.clone(),
        approved_by_user_id: None,
        approved_at_ms: None,
        rejected_by_user_id: None,
        rejected_at_ms: None,
        created_at_ms: input.now_ms,
    }
}

impl Ledger {
    pub async fn stage_automation_revision(
        &self,
        input: &StageRevisionInput,
    ) -> Result<StageRevisionResult> {
        let _held = self.lock().await;
        Ok(self.stage(input, None, None).await?.0)
    }

    /// Stage a revision that is bound to a saved Agent revision.
    pub async fn stage_bound_automation(
        &self,
        input: &StageRevisionInput,
        agent: &str,
        revision: i64,
    ) -> Result<StageRevisionResult> {
        let _held = self.lock().await;
        let owner = &input.owner_user_id;
        let definition = self.store.agent_revision(owner, agent, revision).await?;
        let bound = Bound {
            id: agent,
            revision,
            definition: &definition.context("agent_not_found")?,
            private: self.store.next_private_revision(owner, agent).await?,
        };
        Ok(self.stage(input, Some(bound), None).await?.0)
    }

    pub(super) async fn staged(
        &self,
        state: ActorState,
        receipt: &Receipt,
        replayed: bool,
    ) -> Result<StageRevisionResult> {
        let id = receipt.value["revision_id"].as_str().unwrap_or_default();
        let revision = state.revision(id).cloned().context("revision_not_found")?;
        Ok(StageRevisionResult {
            revision: self.full_revision(revision).await?.0,
            automation: state.automation,
            replayed,
        })
    }

    async fn staged_target(&self, input: &StageRevisionInput) -> Result<Option<ActorState>> {
        let all = self.all().await?.into_iter();
        let mut mine = all.filter(|state| state.owned_by(&input.owner_user_id));
        let archived = AutomationState::Archived;
        if let Some(id) = &input.existing_automation_id {
            let found = mine.find(|state| state.automation.id == *id);
            let found = found.context("automation_not_found")?;
            ensure!(
                found.automation.state != archived,
                "automation_archived: cannot stage new revisions onto archived automation"
            );
            return Ok(Some(found));
        }
        let live: Vec<_> = mine.filter(|s| s.automation.state != archived).collect();
        let count = live.len();
        let found = live.into_iter().find(|s| s.automation.slug == input.slug);
        ensure!(
            found.is_some()
                || i64::try_from(count).unwrap_or(i64::MAX) < input.max_automations_per_owner,
            "quota_exceeded: owner already has {count} automations (limit {})",
            input.max_automations_per_owner
        );
        Ok(found)
    }

    /// Make room in the owner's quota by forgetting the oldest revisions that
    /// nothing refers to.
    async fn make_room(&self, input: &StageRevisionInput, needed: i64) -> Result<()> {
        let mut mine = self.all().await?;
        mine.retain(|state| state.owned_by(&input.owner_user_id));
        let revisions = || mine.iter().flat_map(|state| &state.revisions);
        let mut stored: i64 = revisions().map(|revision| revision.bundle_bytes).sum();
        let mut old: Vec<_> = revisions().collect();
        old.retain(|revision| {
            let status = revision.approval_status;
            matches!(
                status,
                ApprovalStatus::Rejected | ApprovalStatus::Superseded
            )
        });
        old.sort_by_key(|revision| revision.created_at_ms);
        let mut pruned = 0;
        for revision in old {
            if stored.saturating_add(needed) <= input.max_owner_bytes || pruned == MAX_PRUNED {
                break;
            }
            let turn = json!({"type": "prune", "revision_ids": [revision.id]});
            let (_, gone) = self.commit(&revision.automation_id, turn).await?;
            if gone.as_array().is_some_and(|gone| !gone.is_empty()) {
                self.drop_body(&revision.id).await?;
                stored -= revision.bundle_bytes;
                pruned += 1;
            }
        }
        ensure!(
            stored.saturating_add(needed) <= input.max_owner_bytes,
            "quota_exceeded: owner staged revision bytes {stored} + {needed} exceeds limit {}",
            input.max_owner_bytes
        );
        Ok(())
    }

    /// Commit a revision. The lock is held. With `head`, the revision belongs
    /// to an Agent edit, which saves the private Agent revision returned.
    async fn stage(
        &self,
        input: &StageRevisionInput,
        agent: Option<Bound<'_>>,
        head: Option<&str>,
    ) -> Result<(StageRevisionResult, Option<PrivateRevision>)> {
        if let Some(caller) = &input.caller_placement {
            same_place(
                caller,
                &input.execution_machine_id,
                &input.runtime_machine_id,
            )?;
        }
        no_nul(input)?;
        let (owner, operation) = (&input.owner_user_id, &input.operation_id);
        if let Some((state, receipt)) = self.replay(owner, operation, &input.request_hash).await? {
            return Ok((self.staged(state, &receipt, true).await?, None));
        }
        let existing = self.staged_target(input).await?;
        if let (Some(caller), Some(state)) = (&input.caller_placement, &existing) {
            let automation = &state.automation;
            let current = automation.active_revision_id.as_ref();
            let current = current.or(automation.pending_revision_id.as_ref());
            if let Some(revision) = current.and_then(|id| state.revision(id)) {
                let runtime = &revision.runtime_machine_id;
                same_place(caller, &revision.execution_machine_id, runtime)?;
            }
        }
        let pending = existing.iter().flat_map(|state| &state.revisions);
        let pending = pending.filter(|r| r.approval_status == ApprovalStatus::Pending);
        let pending = i64::try_from(pending.count())?;
        ensure!(
            pending < input.max_pending_revisions_per_automation,
            "quota_exceeded: automation already has {pending} pending revisions (limit {})",
            input.max_pending_revisions_per_automation
        );

        let automation = existing.map_or_else(|| new_automation(input), |state| state.automation);
        let mut revision = new_revision(mint_m("arev"), &automation.id, input);
        let mut binding = None;
        if let Some(agent) = agent {
            let source = (agent.revision, agent.definition);
            let (copy, definition) = bind(
                input,
                &automation.id,
                &revision.id,
                agent.id,
                source,
                agent.private,
            )?;
            revision.definition_digest = definition;
            binding = Some(copy);
        }
        revision.bundle_bytes = stored_bytes(input, binding.as_ref());
        self.make_room(input, revision.bundle_bytes).await?;

        let private = binding.as_ref().and_then(|copy| {
            (copy.agent_revision >= PRIVATE_REVISIONS).then(|| PrivateRevision {
                number: copy.agent_revision,
                definition: copy.agent.clone(),
            })
        });
        if let (Some(row), Some(agent), None) = (&private, agent, head) {
            self.store
                .add_private_revision(owner, agent.id, row)
                .await?;
        }
        let body = serde_json::to_value(RevisionBody {
            canonical_config_json: input.canonical_config_json.clone(),
            prompt_text: input.prompt_text.clone(),
            context_files_json: input.context_files_json.clone(),
            pinned_files_json: input.pinned_files_json.clone(),
            binding,
        })?;
        ensure!(
            body.to_string().len() <= MAX_BODY_BYTES,
            "quota_exceeded: the automation bundle is larger than {MAX_BODY_BYTES} bytes as JSON"
        );
        self.put_body(&revision.id, body).await?;
        self.turn(INDEX, json!({"type": "index.add", "id": automation.id}))
            .await?;
        let turn = json!({
            "type": "stage", "automation": automation, "revision": without_text(&revision)?,
            "title": input.title, "description": input.description, "expected_head": head,
            "max_pending": input.max_pending_revisions_per_automation,
            "operation_id": operation, "request_hash": input.request_hash, "now_ms": input.now_ms,
        });
        let state = match self.commit(&automation.id, turn).await {
            Ok((state, _)) => state,
            Err(error) => {
                self.drop_body(&revision.id).await?;
                return Err(error);
            }
        };
        let committed = state.revision(&revision.id).cloned();
        let committed = committed.context("lost automation revision")?;
        let result = StageRevisionResult {
            revision: self.full_revision(committed).await?.0,
            automation: state.automation,
            replayed: false,
        };
        Ok((result, private))
    }

    /// Stage `plans` for a new revision of an Agent and then save that with
    /// `save`, which gets the private Agent revisions they need and their IDs.
    pub async fn restage<T>(
        &self,
        owner: &str,
        from: Rebind<'_>,
        (id, revision, definition): (&str, i64, &AgentRevision),
        plans: &[Restage],
        save: impl AsyncFnOnce(Vec<PrivateRevision>, Vec<String>) -> Result<T>,
    ) -> Result<T> {
        let _held = self.lock().await;
        self.mark_orphans().await?;
        let mut targets = self.automation_agent_targets(owner, from.source).await?;
        ensure!(
            from.expected
                .is_none_or(|all| all.iter().eq(targets.iter().map(|(a, b)| (a, b)))),
            "agent_conflict"
        );
        let selected = from.selected;
        targets.retain(|(id, _)| selected.is_none_or(|ids| ids.contains(id)));
        let planned = plans.iter().map(|plan| {
            let automation = plan.input.existing_automation_id.as_ref();
            (automation, &plan.head)
        });
        let current = targets.iter().map(|(id, head)| (Some(id), head));
        ensure!(
            current.eq(planned)
                && selected.is_none_or(|ids| ids.len() == targets.len())
                && plans.iter().all(|plan| plan.input.owner_user_id == owner
                    && plan.input.caller_placement.is_none()),
            "agent_conflict"
        );
        let mut staged = Vec::new();
        let mut private = Vec::new();
        let bound = Bound {
            id,
            revision,
            definition,
            private: self.store.next_private_revision(owner, id).await?,
        };
        // True for an adopted Agent, which says nothing about this edit.
        let existed = self
            .store
            .agent_revision(owner, id, revision)
            .await?
            .is_some();
        for plan in plans {
            match self.restage_one(plan, bound, private.len()).await {
                Ok((id, row)) => {
                    staged.push(id);
                    private.extend(row);
                }
                Err(error) => {
                    self.unstage(&staged, plans).await?;
                    return Err(error);
                }
            }
        }
        let saved = save(private, staged.clone()).await;
        if saved.is_err() {
            // The save can have failed after it was committed.
            let stored = self.store.agent_revision(owner, id, revision).await?;
            if existed || stored.as_ref() != Some(definition) {
                self.unstage(&staged, plans).await?;
            }
        }
        saved
    }

    async fn restage_one(
        &self,
        plan: &Restage,
        mut bound: Bound<'_>,
        used: usize,
    ) -> Result<(String, Option<PrivateRevision>)> {
        self.executable_automation_revision(&plan.head).await?;
        bound.private -= i64::try_from(used)?;
        let (result, row) = self
            .stage(&plan.input, Some(bound), Some(&plan.head))
            .await?;
        ensure!(!result.replayed, "agent_conflict");
        Ok((result.revision.id, row))
    }

    /// Take back revisions of `plans` whose Agent edit did not happen.
    async fn unstage(&self, staged: &[String], plans: &[Restage]) -> Result<()> {
        for (revision, plan) in staged.iter().zip(plans) {
            let automation = plan.input.existing_automation_id.as_deref();
            let automation = automation.context("automation_not_found")?;
            let state = self.require(automation).await?;
            let active = state.automation.active_revision_id.as_ref() == Some(&plan.head);
            let turn = json!({
                "type": "unstage", "revision_id": revision,
                "previous": (!active).then_some(&plan.head), "now_ms": plan.input.now_ms,
            });
            self.commit(automation, turn).await?;
            self.drop_body(revision).await?;
        }
        Ok(())
    }
}

/// A revision as the automation keeps it.
pub(super) fn without_text(revision: &AutomationRevisionRecord) -> Result<Value> {
    let mut value = serde_json::to_value(revision)?;
    if let Some(fields) = value.as_object_mut() {
        for text in [
            "canonical_config_json",
            "prompt_text",
            "context_files_json",
            "pinned_files_json",
        ] {
            fields.remove(text);
        }
    }
    Ok(value)
}
