//! The changes of a definition in the Home ledger. Each is one commit, asks the
//! same questions in the same order as the statements for the main Store, and
//! gives the same errors.
use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};

use super::{
    ledger::{
        Definition, ExperimentTables, add_audit, add_revision, add_snapshot, definition, owned,
        proposal, proposal_of_operation, put_definition, put_proposal,
    },
    ledger_users::ensure_present,
    queries::{CommitProposalInput, CreateProposalInput, now_ms},
    types::{
        ExperimentActorKind, ExperimentAuditRecord, ExperimentDecisionSnapshotRecord,
        ExperimentPolicyFloors, ExperimentProposalRecord, ExperimentRecord,
        ExperimentRevisionRecord, ExperimentSpec, ExperimentState, ProposalAction, ProposalState,
    },
};
use crate::{actor_ledger::CoreTx, store::ledger_place::Home};

type Tx<'a> = CoreTx<'a, ExperimentTables>;

/// Who asks for a change, for the audit log.
#[derive(Clone)]
pub(super) struct Asker {
    pub(super) kind: ExperimentActorKind,
    pub(super) session: Option<String>,
    pub(super) principal_json: String,
    pub(super) operation: Option<String>,
    pub(super) reason: String,
}

impl Asker {
    pub(super) fn new(
        kind: ExperimentActorKind,
        session: Option<&str>,
        principal_json: &str,
        operation: Option<&str>,
        reason: &str,
    ) -> Self {
        Self {
            kind,
            session: session.map(str::to_owned),
            principal_json: principal_json.into(),
            operation: operation.map(str::to_owned),
            reason: reason.into(),
        }
    }

    fn log(
        self,
        tx: &Tx<'_>,
        experiment: &str,
        revisions: (Option<i64>, i64),
        action: &str,
        summary: String,
        ts: i64,
    ) -> Result<()> {
        add_audit(
            tx,
            ExperimentAuditRecord {
                id: 0,
                experiment_id: experiment.into(),
                actor_kind: self.kind.as_str().into(),
                actor_session_id: self.session,
                origin_principal_json: self.principal_json,
                operation_id: self.operation,
                before_revision: revisions.0,
                after_revision: revisions.1,
                action: action.into(),
                change_summary_json: summary,
                reason: self.reason,
                ts_ms: ts,
            },
        )
    }
}

fn existing(tx: &Tx<'_>, owner: &str, id: &str) -> Result<Definition> {
    definition(tx, owner, id)?.context("not_found")
}

fn revision_of(record: &ExperimentRecord) -> ExperimentRevisionRecord {
    ExperimentRevisionRecord {
        experiment_id: record.id.clone(),
        revision: record.revision,
        spec_sha256: record.spec_sha256.clone(),
        spec_json: record.spec_json.clone(),
        created_at_ms: record.updated_at_ms,
    }
}

impl Home {
    pub(super) async fn create_experiment(
        &self,
        owner: &str,
        spec: &ExperimentSpec,
        floors: ExperimentPolicyFloors,
        asker: Asker,
    ) -> Result<ExperimentRecord> {
        spec.validate(floors)?;
        let (spec_json, spec_sha256) = spec.canonical_json_and_sha256()?;
        let ts = now_ms();
        let record = ExperimentRecord {
            id: spec.id.clone(),
            owner_user_id: owner.into(),
            name: spec.name.clone(),
            description: spec.description.clone(),
            layer: spec.layer,
            state: ExperimentState::Draft,
            revision: 1,
            spec_sha256,
            spec_json,
            safety_fenced: false,
            fenced_capability_json: None,
            winner_arm: None,
            halt_reason: None,
            created_at_ms: ts,
            started_at_ms: None,
            updated_at_ms: ts,
            concluded_at_ms: None,
        };
        self.write::<ExperimentTables, _>(move |tx| {
            let known: bool = tx.query_row(
                "SELECT EXISTS(SELECT 1 FROM core_experiments_definitions WHERE id=?)",
                [&record.id],
                |row| row.get(0),
            )?;
            ensure!(!known, "INSERT experiment {}", record.id);
            ensure_present(tx, &record.owner_user_id)?;
            put_definition(
                tx,
                &Definition {
                    record: record.clone(),
                    fenced_below: 0,
                },
            )?;
            add_revision(tx, &revision_of(&record))?;
            let summary =
                json!({"layer": record.layer.as_str(), "spec_sha256": record.spec_sha256});
            asker.log(
                tx,
                &record.id,
                (None, 1),
                "create_draft",
                summary.to_string(),
                ts,
            )?;
            Ok(record)
        })
        .await
    }

    pub(super) async fn update_draft(
        &self,
        owner: &str,
        expected_revision: i64,
        spec: &ExperimentSpec,
        floors: ExperimentPolicyFloors,
        asker: Asker,
    ) -> Result<ExperimentRecord> {
        spec.validate(floors)?;
        let (spec_json, spec_sha256) = spec.canonical_json_and_sha256()?;
        let ts = now_ms();
        let (owner, spec) = (owner.to_owned(), spec.clone());
        self.write::<ExperimentTables, _>(move |tx| {
            let mut row = existing(tx, &owner, &spec.id)?;
            let record = &mut row.record;
            ensure!(
                record.state == ExperimentState::Draft,
                "experiment_not_draft"
            );
            ensure!(record.revision == expected_revision, "revision_conflict");
            let summary = json!({"before_sha256": record.spec_sha256, "after_sha256": spec_sha256});
            record.name = spec.name;
            record.description = spec.description;
            record.layer = spec.layer;
            record.revision += 1;
            record.spec_sha256 = spec_sha256;
            record.spec_json = spec_json;
            record.updated_at_ms = ts;
            put_definition(tx, &row)?;
            add_revision(tx, &revision_of(&row.record))?;
            asker.log(
                tx,
                &row.record.id,
                (Some(expected_revision), row.record.revision),
                "update_draft",
                summary.to_string(),
                ts,
            )?;
            Ok(row.record)
        })
        .await
    }

    pub(super) async fn pause(
        &self,
        owner: &str,
        id: &str,
        expected_revision: Option<i64>,
        asker: Asker,
    ) -> Result<ExperimentRecord> {
        let (owner, id, ts) = (owner.to_owned(), id.to_owned(), now_ms());
        self.write::<ExperimentTables, _>(move |tx| {
            let mut row = existing(tx, &owner, &id)?;
            let before = row.record.revision;
            ensure!(
                expected_revision.is_none_or(|expected| expected == before),
                "revision_conflict"
            );
            ensure!(
                row.record.state == ExperimentState::Running,
                "experiment_not_running"
            );
            row.record.state = ExperimentState::Paused;
            row.record.halt_reason = Some(asker.reason.clone());
            row.record.revision += 1;
            row.record.updated_at_ms = ts;
            put_definition(tx, &row)?;
            let summary = json!({"reason": asker.reason}).to_string();
            let revisions = (Some(before), row.record.revision);
            asker.log(tx, &id, revisions, "pause", summary, ts)?;
            Ok(row.record)
        })
        .await
    }

    /// The safety stop. It also fences every assignment made until now.
    pub(super) async fn halt(
        &self,
        owner: &str,
        id: &str,
        capability: &Value,
        asker: Asker,
    ) -> Result<ExperimentRecord> {
        let (owner, id, ts) = (owner.to_owned(), id.to_owned(), now_ms());
        let capability = capability.clone();
        self.write::<ExperimentTables, _>(move |tx| {
            let mut row = existing(tx, &owner, &id)?;
            let before = row.record.revision;
            row.record.state = ExperimentState::HaltedSafety;
            row.record.safety_fenced = true;
            row.record.fenced_capability_json = Some(capability.to_string());
            row.record.halt_reason = Some(asker.reason.clone());
            row.record.revision += 1;
            row.record.updated_at_ms = ts;
            row.fenced_below = row.record.revision;
            put_definition(tx, &row)?;
            let summary = json!({"fenced_capability": capability, "reason": asker.reason});
            let revisions = (Some(before), row.record.revision);
            asker.log(
                tx,
                &id,
                revisions,
                "halt_safety_fence",
                summary.to_string(),
                ts,
            )?;
            Ok(row.record)
        })
        .await
    }

    pub(super) async fn propose(
        &self,
        input: &CreateProposalInput,
    ) -> Result<ExperimentProposalRecord> {
        let (input, ts) = (input.clone(), now_ms());
        self.write::<ExperimentTables, _>(move |tx| {
            let experiment = existing(tx, &input.owner_user_id, &input.experiment_id)?.record;
            ensure!(
                experiment.revision == input.expected_revision,
                "revision_conflict"
            );
            ensure!(
                experiment.spec_sha256 == input.spec_sha256,
                "spec_digest_mismatch"
            );
            ensure!(
                proposal(tx, &input.proposal_id)?.is_none(),
                "proposal {} exists",
                input.proposal_id
            );
            serde_json::from_str::<Value>(&input.payload_json).context("invalid payload")?;
            let record = ExperimentProposalRecord {
                proposal_id: input.proposal_id,
                experiment_id: input.experiment_id,
                owner_user_id: input.owner_user_id,
                expected_revision: input.expected_revision,
                spec_sha256: input.spec_sha256,
                transition_action: input.transition_action,
                payload_json: input.payload_json,
                proposer_kind: input.proposer_kind.as_str().into(),
                proposer_session_id: input.proposer_session_id.clone(),
                origin_principal_json: input.origin_principal_json.clone(),
                state: ProposalState::Pending,
                approver_kind: None,
                operation_id: None,
                receipt_json: None,
                created_at_ms: ts,
                resolved_at_ms: None,
            };
            put_proposal(tx, &record)?;
            let asker = Asker::new(
                input.proposer_kind,
                input.proposer_session_id.as_deref(),
                &input.origin_principal_json,
                None,
                "",
            );
            let summary =
                json!({"proposal_id": record.proposal_id, "spec_sha256": record.spec_sha256});
            asker.log(
                tx,
                &record.experiment_id,
                (Some(experiment.revision), experiment.revision),
                &format!("propose_{}", record.transition_action.as_str()),
                summary.to_string(),
                ts,
            )?;
            Ok(record)
        })
        .await
    }

    /// Commit an approved proposal. The same operation again gets the same
    /// answer.
    pub(super) async fn commit(
        &self,
        input: &CommitProposalInput,
    ) -> Result<(ExperimentRecord, ExperimentProposalRecord)> {
        let (input, ts) = (input.clone(), now_ms());
        self.write::<ExperimentTables, _>(move |tx| {
            let owner = &input.owner_user_id;
            let mine = |row: &ExperimentProposalRecord| row.owner_user_id == *owner;
            if let Some(done) = proposal_of_operation(tx, &input.operation_id)?.filter(mine) {
                ensure!(
                    done.proposal_id == input.proposal_id,
                    "operation_id_conflict"
                );
                return Ok((existing(tx, owner, &done.experiment_id)?.record, done));
            }
            let mut decided = proposal(tx, &input.proposal_id)?
                .filter(mine)
                .context("proposal_not_found")?;
            ensure!(
                decided.state == ProposalState::Pending,
                "proposal_not_pending"
            );
            let mut row = existing(tx, owner, &decided.experiment_id)?;
            let before = row.record.revision;
            ensure!(before == decided.expected_revision, "revision_conflict");
            ensure!(
                row.record.spec_sha256 == decided.spec_sha256,
                "spec_digest_mismatch"
            );
            transition(tx, &mut row.record, &decided, &input, ts)?;
            put_definition(tx, &row)?;
            add_revision(tx, &revision_of(&row.record))?;

            let action = decided.transition_action.as_str();
            let receipt = json!({
                "status": "committed",
                "proposal_id": decided.proposal_id,
                "experiment_id": row.record.id,
                "action": action,
                "before_revision": before,
                "after_revision": row.record.revision,
                "spec_sha256": row.record.spec_sha256,
                "operation_id": input.operation_id,
                "committed_at_ms": ts,
            })
            .to_string();
            decided.state = ProposalState::Committed;
            decided.approver_kind = Some(input.approver_kind.as_str().into());
            decided.operation_id = Some(input.operation_id.clone());
            decided.receipt_json = Some(receipt.clone());
            decided.resolved_at_ms = Some(ts);
            put_proposal(tx, &decided)?;
            let asker = Asker::new(
                input.approver_kind,
                None,
                &decided.origin_principal_json,
                Some(&input.operation_id),
                &input.reason,
            );
            asker.log(
                tx,
                &row.record.id,
                (Some(before), row.record.revision),
                &format!("commit_{action}"),
                receipt,
                ts,
            )?;
            Ok((row.record, decided))
        })
        .await
    }

    pub(super) async fn reject(
        &self,
        owner: &str,
        id: &str,
        approver: ExperimentActorKind,
        reason: &str,
    ) -> Result<ExperimentProposalRecord> {
        let (owner, id, ts) = (owner.to_owned(), id.to_owned(), now_ms());
        let reason = reason.to_owned();
        self.write::<ExperimentTables, _>(move |tx| {
            let mut decided = proposal(tx, &id)?
                .filter(|row| row.owner_user_id == owner)
                .context("proposal_not_found")?;
            ensure!(
                decided.state == ProposalState::Pending,
                "proposal_not_pending"
            );
            let receipt = json!({
                "status": "rejected",
                "proposal_id": id,
                "reason": reason,
                "rejected_at_ms": ts,
            })
            .to_string();
            decided.state = ProposalState::Rejected;
            decided.approver_kind = Some(approver.as_str().into());
            decided.receipt_json = Some(receipt.clone());
            decided.resolved_at_ms = Some(ts);
            put_proposal(tx, &decided)?;
            let asker = Asker::new(
                approver,
                None,
                &decided.origin_principal_json,
                None,
                &reason,
            );
            let revision = decided.expected_revision;
            asker.log(
                tx,
                &decided.experiment_id,
                (Some(revision), revision),
                "reject_proposal",
                receipt,
                ts,
            )?;
            Ok(decided)
        })
        .await
    }

    pub(super) async fn add_snapshot(&self, row: &ExperimentDecisionSnapshotRecord) -> Result<()> {
        let row = row.clone();
        self.write::<ExperimentTables, _>(move |tx| add_snapshot(tx, &row))
            .await
    }
}

/// What the approved action makes of the experiment.
fn transition(
    tx: &Tx<'_>,
    record: &mut ExperimentRecord,
    decided: &ExperimentProposalRecord,
    input: &CommitProposalInput,
    ts: i64,
) -> Result<()> {
    let action = decided.transition_action;
    match action {
        ProposalAction::Start | ProposalAction::Resume => {
            let from = if action == ProposalAction::Start {
                ExperimentState::Draft
            } else {
                ExperimentState::Paused
            };
            ensure!(record.state == from, "invalid_state_transition");
            ensure!(!record.safety_fenced, "experiment_safety_fenced");
            ensure!(input.floors.enabled, "experiments_disabled");
            let mut running = owned(tx, &input.owner_user_id)?;
            running.retain(|row| row.state == ExperimentState::Running);
            ensure!(
                running.len() < input.floors.max_active_experiments,
                "max_active_experiments_reached"
            );
            ensure!(
                running.iter().all(|row| row.layer != record.layer),
                "layer_already_has_running_experiment"
            );
            record.state = ExperimentState::Running;
            record.halt_reason = None;
            if action == ProposalAction::Start {
                record.started_at_ms.get_or_insert(ts);
            }
        }
        ProposalAction::Conclude => {
            ensure!(
                matches!(
                    record.state,
                    ExperimentState::Running | ExperimentState::Paused
                ),
                "invalid_state_transition"
            );
            let payload: Value = serde_json::from_str(&decided.payload_json).unwrap_or(json!({}));
            record.state = ExperimentState::Concluded;
            record.winner_arm = payload["winner_arm"].as_str().map(str::to_owned);
            record.concluded_at_ms = Some(ts);
        }
        ProposalAction::ClearSafetyFence => {
            ensure!(
                record.state == ExperimentState::HaltedSafety || record.safety_fenced,
                "experiment_not_safety_fenced"
            );
            record.state = ExperimentState::Paused;
            record.safety_fenced = false;
            record.fenced_capability_json = None;
            record.halt_reason = Some("safety_fence_cleared".into());
        }
        ProposalAction::SetWeights => anyhow::bail!("fixed_allocation_only_in_v1"),
    }
    record.revision += 1;
    record.updated_at_ms = ts;
    Ok(())
}
