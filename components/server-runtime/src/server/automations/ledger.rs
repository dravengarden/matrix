//! Reads and writes of automations, which are actors of the `automation` Pack.
//!
//! One actor holds an automation with its revisions, approvals, schedule and
//! runs. `automation:index` names them all. The long texts of a revision or a
//! run live in an actor of their own, so that a state stays small. Every rule
//! about one automation is in the Pack. This module checks what the Pack
//! cannot see: grants, the runs of other automations and the owner's quotas.
//!
//! `lock` makes a decision that spans several automations, or an automation
//! and the Store's Agents, one at a time. Take it before any Store
//! transaction and never keep it while a prompt or a network call is sent.

#[cfg(all(test, target_os = "linux"))]
mod lease_tests;
pub mod restored;
mod runs;
mod stage;
#[cfg(all(test, target_os = "linux"))]
pub(in crate::server) mod tests;

use std::sync::{Arc, Weak};
use std::time::Duration;

use anyhow::{Context as _, Result, bail, ensure};
use futures::future::BoxFuture;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use tokio::sync::{Mutex, OwnedMutexGuard};

pub use stage::{Rebind, Restage};

use super::COMPONENT;
use crate::model::short_id::mint_m;
use crate::server::home_admission_http::HomeAdmissionHttpService;
use crate::store::Store;
use crate::store::agents::{AgentUse, AgentUseCheck};
use crate::store::automations::{
    ApprovalChallengeRecord, AutomationRecord, AutomationRevisionRecord, AutomationRunRecord,
    AutomationState, BindingCopy, ChallengeAction, ChallengeKind, ConsumeChallengeInput,
    CreateChallengeInput, OperationReceiptRecord, binding_refused, check_grant, refuse,
};

const INDEX: &str = "automation:index";
const NEVER_SAVED: &str =
    "The Agent change that this revision was staged for was never saved. Stage it again.";

#[derive(Clone)]
pub struct Ledger {
    home: Weak<HomeAdmissionHttpService>,
    store: Store,
    lock: Arc<Mutex<()>>,
}

/// Automations of an earlier release that have no actor. They would be missing
/// without a word, so none is offered until somebody has looked.
#[derive(Clone, Copy, Debug)]
pub struct NotMoved(pub usize);

impl std::fmt::Display for NotMoved {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(
            f,
            "Automations of an earlier release are missing in this Home: {}. \
             All automations stay off until this is repaired. Nothing was changed.",
            self.0
        )
    }
}

impl std::error::Error for NotMoved {}

impl std::ops::Deref for Ledger {
    type Target = Store;
    fn deref(&self) -> &Store {
        &self.store
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Challenge {
    #[serde(flatten)]
    record: ApprovalChallengeRecord,
    token_sha256: String,
}

#[derive(Clone, Serialize, Deserialize)]
struct Fence {
    run_id: String,
    machine_id: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Receipt {
    operation_id: String,
    action: String,
    request_hash: String,
    value: Value,
    created_at_ms: i64,
}

#[derive(Clone, Serialize, Deserialize)]
struct Outcome {
    op: String,
    error: Option<String>,
    value: Value,
}

/// The state of `automation:<id>`.
#[derive(Clone, Serialize, Deserialize)]
struct ActorState {
    automation: AutomationRecord,
    revisions: Vec<AutomationRevisionRecord>,
    runs: Vec<AutomationRunRecord>,
    challenges: Vec<Challenge>,
    fences: Vec<Fence>,
    receipts: Vec<Receipt>,
    results: Vec<Outcome>,
    wake_at_ms: Option<i64>,
}

impl ActorState {
    fn owned_by(&self, owner: &str) -> bool {
        self.automation.owner_user_id == owner
    }

    fn revision(&self, id: &str) -> Option<&AutomationRevisionRecord> {
        self.revisions.iter().find(|revision| revision.id == id)
    }

    fn run(&self, id: &str) -> Option<&AutomationRunRecord> {
        self.runs.iter().find(|run| run.id == id)
    }

    /// The newest revision: what an edit of its Agent would replace.
    fn head(&self) -> Option<&str> {
        let automation = &self.automation;
        let head = automation.pending_revision_id.as_ref();
        head.or(automation.active_revision_id.as_ref())
            .map(String::as_str)
    }
}

/// The text of a revision, and what it may run as.
#[derive(Serialize, Deserialize)]
struct RevisionBody {
    canonical_config_json: String,
    prompt_text: String,
    context_files_json: String,
    pinned_files_json: String,
    binding: Option<BindingCopy>,
}

/// The text of a run's result. `run` is there once it has ended, because the
/// automation forgets old runs.
#[derive(Default, Serialize, Deserialize)]
struct RunBody {
    summary_md: Option<String>,
    outcome_json: Option<String>,
    artifacts_json: Option<String>,
    usage_json: Option<String>,
    run: Option<AutomationRunRecord>,
}

fn actor(id: &str) -> String {
    format!("automation:{id}")
}

fn body_actor(id: &str) -> String {
    format!("automation-body:{id}")
}

impl Ledger {
    /// The automations of `home`. Refuses with [`NotMoved`], and changes
    /// nothing, if one of an earlier release is missing there. After a restore
    /// they are paused first.
    pub async fn open(home: &Arc<HomeAdmissionHttpService>, store: Store) -> Result<Self> {
        let ledger = Self {
            home: Arc::downgrade(home),
            store,
            lock: Arc::default(),
        };
        let mut missing = 0;
        for id in ledger.store.old_automations().await? {
            missing += usize::from(ledger.state_value(&actor(&id)).await?.is_none());
        }
        ensure!(missing == 0, NotMoved(missing));
        let _held = ledger.lock().await;
        ledger.pause_after_restore(super::now_ms()).await?;
        ledger.mark_orphans().await?;
        ledger.reset_leases().await?;
        ledger.store.set_agent_use(ledger.agent_use_check());
        Ok(ledger)
    }

    async fn lock(&self) -> OwnedMutexGuard<()> {
        self.lock.clone().lock_owned().await
    }

    /// Commit one input under an operation ID of its own, which is returned.
    fn turn<'a>(&'a self, actor: &'a str, input: Value) -> BoxFuture<'a, Result<String>> {
        // Boxed, because callers nest deeply.
        Box::pin(async move {
            let home = self.home.upgrade().context("automations_unavailable")?;
            let op = mint_m("aop");
            let mut attempts = 0;
            loop {
                let turn = home.component_turn(COMPONENT, actor, &op, input.clone());
                match turn.await {
                    Ok(_) => return Ok(op),
                    // Another turn of this actor committed first.
                    Err(error) if error.to_string() == "stale revision" && attempts < 8 => {
                        attempts += 1;
                        tokio::time::sleep(Duration::from_millis(20 * attempts)).await;
                    }
                    Err(error) => return Err(error),
                }
            }
        })
    }

    fn state_value<'a>(&'a self, actor: &'a str) -> BoxFuture<'a, Result<Option<Value>>> {
        Box::pin(async move {
            let home = self.home.upgrade().context("automations_unavailable")?;
            home.local_state(actor).await
        })
    }

    async fn read<T: serde::de::DeserializeOwned>(&self, actor: &str) -> Result<Option<T>> {
        let state = self.state_value(actor).await?;
        Ok(state.map(serde_json::from_value).transpose()?)
    }

    async fn state(&self, id: &str) -> Result<Option<ActorState>> {
        self.read(&actor(id)).await
    }

    async fn require(&self, id: &str) -> Result<ActorState> {
        self.state(id).await?.context("automation_not_found")
    }

    /// Commit one input to an automation. A refusal is an error whose text is
    /// the Pack's code for it.
    async fn commit(&self, id: &str, input: Value) -> Result<(ActorState, Value)> {
        let op = self.turn(&actor(id), input).await?;
        let state = self.require(id).await?;
        let result = state.results.iter().find(|result| result.op == op);
        let result = result.context("lost automation result")?.clone();
        if let Some(error) = result.error {
            bail!(error);
        }
        Ok((state, result.value))
    }

    async fn put_body(&self, id: &str, body: impl Serialize) -> Result<()> {
        let input = json!({"type": "body.put", "body": body});
        self.turn(&body_actor(id), input).await.map(|_| ())
    }

    async fn drop_body(&self, id: &str) -> Result<()> {
        let input = json!({"type": "body.drop"});
        self.turn(&body_actor(id), input).await.map(|_| ())
    }

    async fn body<T: serde::de::DeserializeOwned>(&self, id: &str) -> Result<Option<T>> {
        #[derive(Deserialize)]
        #[serde(bound = "T: serde::de::DeserializeOwned")]
        struct Body<T> {
            body: Option<T>,
        }
        let state: Option<Body<T>> = self.read(&body_actor(id)).await?;
        Ok(state.and_then(|state| state.body))
    }

    async fn all(&self) -> Result<Vec<ActorState>> {
        #[derive(Default, Deserialize)]
        struct Index {
            ids: Vec<String>,
        }
        let index: Option<Index> = self.read(INDEX).await?;
        let mut found = Vec::new();
        for id in index.unwrap_or_default().ids {
            // An automation whose first revision was refused has no state.
            found.extend(self.state(&id).await?);
        }
        Ok(found)
    }

    pub async fn list_automations(
        &self,
        owner: &str,
        include_archived: bool,
    ) -> Result<Vec<AutomationRecord>> {
        let mut found: Vec<_> = self
            .all()
            .await?
            .into_iter()
            .filter(|state| state.owned_by(owner))
            .map(|state| state.automation)
            .filter(|automation| include_archived || automation.state != AutomationState::Archived)
            .collect();
        found.sort_by_key(|automation| std::cmp::Reverse(automation.updated_at_ms));
        Ok(found)
    }

    pub async fn get_automation(
        &self,
        owner: &str,
        id_or_slug: &str,
    ) -> Result<Option<AutomationRecord>> {
        let all = self.list_automations(owner, true).await?;
        let by_id = all.iter().find(|automation| automation.id == id_or_slug);
        let named =
            |a: &&AutomationRecord| a.slug == id_or_slug && a.state != AutomationState::Archived;
        Ok(by_id.or_else(|| all.iter().find(named)).cloned())
    }

    pub async fn get_automation_by_id(&self, id: &str) -> Result<Option<AutomationRecord>> {
        Ok(self.state(id).await?.map(|state| state.automation))
    }

    async fn full_revision(
        &self,
        mut revision: AutomationRevisionRecord,
    ) -> Result<(AutomationRevisionRecord, Option<BindingCopy>)> {
        let body: RevisionBody = self
            .body(&revision.id)
            .await?
            .context("missing text of an automation revision")?;
        revision.canonical_config_json = body.canonical_config_json;
        revision.prompt_text = body.prompt_text;
        revision.context_files_json = body.context_files_json;
        revision.pinned_files_json = body.pinned_files_json;
        Ok((revision, body.binding))
    }

    async fn find_revision(
        &self,
        id: &str,
    ) -> Result<Option<(AutomationRevisionRecord, Option<BindingCopy>)>> {
        for state in self.all().await? {
            if let Some(revision) = state.revision(id) {
                return self.full_revision(revision.clone()).await.map(Some);
            }
        }
        Ok(None)
    }

    pub async fn get_automation_revision(
        &self,
        id: &str,
    ) -> Result<Option<AutomationRevisionRecord>> {
        Ok(self.find_revision(id).await?.map(|(revision, _)| revision))
    }

    fn verify(
        &self,
        revision: &AutomationRevisionRecord,
        binding: Option<&BindingCopy>,
    ) -> Result<()> {
        let placed = self
            .store
            .automation_placed(&revision.provider_id, &revision.runtime_machine_id);
        check_grant(revision, binding, placed)
    }

    /// A revision that the host still lets run.
    async fn granted(&self, state: &ActorState, id: &str) -> Result<AutomationRevisionRecord> {
        let revision = state.revision(id).cloned();
        let revision = revision.ok_or_else(|| refuse("missing revision"))?;
        let (revision, binding) = self.full_revision(revision).await?;
        self.verify(&revision, binding.as_ref())?;
        Ok(revision)
    }

    pub async fn executable_automation_revision(
        &self,
        id: &str,
    ) -> Result<Option<AutomationRevisionRecord>> {
        let found = self.find_revision(id).await?;
        let (revision, binding) = found.ok_or_else(|| refuse("missing revision"))?;
        self.verify(&revision, binding.as_ref())?;
        Ok(Some(revision))
    }

    pub async fn automation_binding(
        &self,
        owner: &str,
        revision: &str,
    ) -> Result<Option<BindingCopy>> {
        let Some((revision, binding)) = self.find_revision(revision).await? else {
            return Ok(None);
        };
        ensure!(
            revision.owner_user_id == owner,
            "invalid automation binding owner"
        );
        Ok(binding)
    }

    /// The Agent of a revision and the Agent's revision it was staged from.
    /// For presentation only: approval and launch use the binding's own copy.
    pub async fn automation_agent_source(
        &self,
        owner: &str,
        revision: &str,
    ) -> Result<Option<(String, i64)>> {
        let binding = self.automation_binding(owner, revision).await?;
        Ok(binding.map(|binding| (binding.agent_id, binding.source)))
    }

    async fn bound_to(&self, revision: Option<&str>, agent: &str) -> Result<bool> {
        let Some(revision) = revision else {
            return Ok(false);
        };
        let body: Option<RevisionBody> = self.body(revision).await?;
        let binding = body.and_then(|body| body.binding);
        Ok(binding.is_some_and(|binding| binding.agent_id == agent))
    }

    /// The automations whose newest revision is bound to an Agent, with it.
    pub async fn automation_agent_targets(
        &self,
        owner: &str,
        agent: &str,
    ) -> Result<Vec<(String, String)>> {
        let mut found = Vec::new();
        for state in self.live(owner).await? {
            if self.bound_to(state.head(), agent).await?
                && let Some(head) = state.head()
            {
                found.push((state.automation.id.clone(), head.to_owned()));
            }
        }
        found.sort();
        Ok(found)
    }

    async fn live(&self, owner: &str) -> Result<Vec<ActorState>> {
        let mut all = self.all().await?;
        all.retain(|state| {
            state.owned_by(owner) && state.automation.state != AutomationState::Archived
        });
        Ok(all)
    }

    async fn agent_use(&self, owner: &str, agent: &str) -> Result<AgentUse> {
        let lock = Box::new(self.lock().await);
        let mut used = AgentUse {
            head: false,
            used: false,
            lock,
        };
        for state in self.live(owner).await? {
            let automation = &state.automation;
            let head = self.bound_to(state.head(), agent).await?;
            used.head |= head;
            used.used |= head
                || self
                    .bound_to(automation.active_revision_id.as_deref(), agent)
                    .await?;
        }
        Ok(used)
    }

    fn agent_use_check(&self) -> AgentUseCheck {
        let ledger = self.clone();
        Arc::new(move |owner, agent| {
            let ledger = ledger.clone();
            Box::pin(async move { ledger.agent_use(&owner, &agent).await })
        })
    }

    /// Whether the Agent revision that `binding` was staged for is saved.
    async fn saved(&self, owner: &str, binding: &BindingCopy) -> Result<bool> {
        let store = &self.store;
        let saved = store
            .agent_revision(owner, &binding.agent_id, binding.agent_revision)
            .await?;
        let source = store
            .agent_revision(owner, &binding.agent_id, binding.source)
            .await?;
        Ok(saved.as_ref() == Some(&binding.agent) && source.is_some())
    }

    /// A pending revision and the Agent edit it belongs to are two commits. If
    /// the second one never came, tell the owner to stage the revision again.
    async fn mark_orphans(&self) -> Result<()> {
        for state in self.all().await? {
            self.mark_orphan(&state).await?;
        }
        Ok(())
    }

    /// Whether the pending revision of `state` is such an orphan.
    async fn mark_orphan(&self, state: &ActorState) -> Result<bool> {
        let automation = &state.automation;
        let Some(pending) = &automation.pending_revision_id else {
            return Ok(false);
        };
        let body: Option<RevisionBody> = self.body(pending).await?;
        let Some(binding) = body.and_then(|body| body.binding) else {
            return Ok(false);
        };
        if self.saved(&automation.owner_user_id, &binding).await? {
            return Ok(false);
        }
        if automation.restage_reason.is_none() {
            tracing::warn!(automation = %automation.id, revision = %pending, "revision must be staged again");
            let input = json!({
                "type": "restage_needed", "revision_id": pending, "reason": NEVER_SAVED,
                "now_ms": super::now_ms(),
            });
            self.commit(&automation.id, input).await?;
        }
        Ok(true)
    }

    /// What approving or resuming would let run must hold its grant now.
    async fn check_decision(
        &self,
        state: &ActorState,
        action: ChallengeAction,
        revision: Option<&str>,
        digest: Option<&str>,
    ) -> Result<()> {
        let selected = match action {
            ChallengeAction::Approve => revision,
            ChallengeAction::ResumeCircuit => state.automation.active_revision_id.as_deref(),
            ChallengeAction::Reject | ChallengeAction::Archive => None,
        };
        let Some(id) = selected else {
            return Ok(());
        };
        let revision = self.granted(state, id).await?;
        if revision.definition_digest.starts_with("v2:") {
            ensure!(
                digest == Some(revision.definition_digest.as_str()),
                "revision_mismatch"
            );
        }
        if action == ChallengeAction::Approve
            && state.automation.pending_revision_id.as_deref() == Some(id)
            && self.mark_orphan(state).await?
        {
            bail!("needs_restage: {NEVER_SAVED}");
        }
        Ok(())
    }

    pub async fn create_automation_approval_challenge(
        &self,
        input: &CreateChallengeInput,
    ) -> Result<ApprovalChallengeRecord> {
        let _held = self.lock().await;
        let state = self.require(&input.automation_id).await?;
        ensure!(
            state.owned_by(&input.owner_user_id),
            "challenge owner mismatch"
        );
        let (revision, digest) = (&input.revision_id, &input.expected_definition_digest);
        self.check_decision(&state, input.action, revision.as_deref(), digest.as_deref())
            .await?;
        let record = ApprovalChallengeRecord {
            challenge_id: mint_m(match input.kind {
                ChallengeKind::Intent => "aint",
                ChallengeKind::Challenge => "achg",
            }),
            automation_id: input.automation_id.clone(),
            owner_user_id: input.owner_user_id.clone(),
            kind: input.kind,
            action: input.action,
            revision_id: input.revision_id.clone(),
            expected_definition_digest: input.expected_definition_digest.clone(),
            expected_context_tree_digest: input.expected_context_tree_digest.clone(),
            expected_pause_epoch: input.expected_pause_epoch,
            expected_state: input.expected_state.clone(),
            operation_id: input.operation_id.clone(),
            browser_session_id: input.browser_session_id.clone(),
            state: "pending".into(),
            expires_at_ms: input.expires_at_ms,
            consumed_at_ms: None,
            created_at_ms: input.now_ms,
        };
        let challenge = Challenge {
            record,
            token_sha256: input.token_sha256.clone(),
        };
        let turn = json!({"type": "challenge", "challenge": challenge});
        self.commit(&input.automation_id, turn).await?;
        Ok(challenge.record)
    }

    pub async fn get_automation_approval_challenge(
        &self,
        id: &str,
    ) -> Result<Option<ApprovalChallengeRecord>> {
        let challenges = self.all().await?.into_iter().flat_map(|s| s.challenges);
        Ok(challenges
            .map(|challenge| challenge.record)
            .find(|record| record.challenge_id == id))
    }

    pub async fn consume_automation_approval_challenge(
        &self,
        input: &ConsumeChallengeInput,
    ) -> Result<AutomationRecord> {
        let _held = self.lock().await;
        let state = self.require(&input.automation_id).await?;
        ensure!(state.owned_by(&input.owner_user_id), "automation_not_found");
        let challenge = self
            .get_automation_approval_challenge(&input.challenge_id)
            .await?;
        if let Some(challenge) = &challenge {
            ensure!(
                challenge.automation_id == input.automation_id,
                "challenge_target_mismatch"
            );
            let (revision, digest) = (
                &challenge.revision_id,
                &challenge.expected_definition_digest,
            );
            // The Pack refuses a used or foreign challenge by its own code.
            if challenge.state == "pending" && challenge.action == input.action {
                self.check_decision(&state, input.action, revision.as_deref(), digest.as_deref())
                    .await?;
            }
        }
        let turn = json!({
            "type": "confirm",
            "challenge_id": input.challenge_id,
            "owner_user_id": input.owner_user_id,
            "action": input.action,
            "token_sha256": input.token_sha256,
            "browser_session_id": input.browser_session_id,
            "operation_id": input.operation_id,
            "expected_revision_id": input.expected_revision_id,
            "expected_definition_digest": input.expected_definition_digest,
            "expected_context_tree_digest": input.expected_context_tree_digest,
            "expected_pause_epoch": input.expected_pause_epoch,
            "next": slot(input.next_slot_at_ms.zip(input.next_due_at_ms)),
            "now_ms": input.now_ms,
        });
        Ok(self.commit(&input.automation_id, turn).await?.0.automation)
    }

    /// The automation in which the owner already used an operation ID, and
    /// what it did there.
    async fn receipt(&self, owner: &str, operation: &str) -> Result<Option<(ActorState, Receipt)>> {
        for state in self.all().await? {
            let found = state.receipts.iter().find(|r| r.operation_id == operation);
            if let Some(receipt) = found.filter(|_| state.owned_by(owner)).cloned() {
                return Ok(Some((state, receipt)));
            }
        }
        Ok(None)
    }

    async fn replay(
        &self,
        owner: &str,
        operation: &str,
        request_hash: &str,
    ) -> Result<Option<(ActorState, Receipt)>> {
        let found = self.receipt(owner, operation).await?;
        if let Some((_, receipt)) = &found {
            ensure!(
                receipt.request_hash == request_hash,
                "operation_id_conflict: operation `{operation}` was already used with different arguments"
            );
        }
        Ok(found)
    }

    pub async fn get_automation_operation_receipt(
        &self,
        owner: &str,
        operation: &str,
    ) -> Result<Option<OperationReceiptRecord>> {
        let Some((state, receipt)) = self.receipt(owner, operation).await? else {
            return Ok(None);
        };
        let response = match receipt.action.as_str() {
            "stage" => json!(self.staged(state, &receipt, true).await?),
            "pause" => json!(state.automation),
            _ => json!(self.admitted(&state, receipt.value.clone()).await?),
        };
        Ok(Some(OperationReceiptRecord {
            owner_user_id: owner.into(),
            operation_id: receipt.operation_id,
            action: receipt.action,
            request_hash: receipt.request_hash,
            status: "committed".into(),
            response_json: response.to_string(),
            created_at_ms: receipt.created_at_ms,
        }))
    }

    /// Whether `result` holds, taking a refused grant for a plain no.
    fn holds<T>(id: &str, result: Result<T>) -> Result<bool> {
        match result {
            Ok(_) => Ok(true),
            Err(error) if binding_refused(&error) => {
                tracing::warn!(revision = id, %error, "skipping refused automation");
                Ok(false)
            }
            Err(error) => Err(error),
        }
    }
}

fn slot(at: Option<(i64, i64)>) -> Value {
    at.map_or(Value::Null, |(slot, due)| json!({"slot": slot, "due": due}))
}
