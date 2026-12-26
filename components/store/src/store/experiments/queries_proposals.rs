//! Approval-bound experiment transition proposals (`create`, `list`, `commit`,
//! `reject`) with single-transaction CAS and crash-recovery `operation_id` replay.

#![allow(clippy::too_many_arguments, clippy::too_many_lines)]

use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};
use serde_json::{Value, json};

use super::queries::{
    CommitProposalInput, CreateProposalInput, decode_experiment_row_sqlite,
    decode_proposal_row_sqlite, insert_audit_tx_sqlite, now_ms,
};
use super::types::{
    ExperimentActorKind, ExperimentProposalRecord, ExperimentRecord, ExperimentState,
    ProposalAction, ProposalState,
};
use crate::store::SqliteStorage;

async fn apply_proposal_transition_tx_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    exp: &ExperimentRecord,
    prop: &ExperimentProposalRecord,
    input: &CommitProposalInput,
    next_rev: i64,
    ts: i64,
) -> Result<()> {
    let payload: Value = serde_json::from_str(&prop.payload_json).unwrap_or(json!({}));
    match prop.transition_action {
        ProposalAction::Start | ProposalAction::Resume => {
            let expected_state = if prop.transition_action == ProposalAction::Start {
                ExperimentState::Draft
            } else {
                ExperimentState::Paused
            };
            ensure!(exp.state == expected_state, "invalid_state_transition");
            ensure!(!exp.safety_fenced, "experiment_safety_fenced");
            ensure!(input.floors.enabled, "experiments_disabled");
            let running_count: i64 = sql::query_scalar(
                "SELECT COUNT(*) FROM experiments WHERE owner_user_id = $1 AND state = 'running'",
            )
            .bind(&input.owner_user_id)
            .fetch_one(&mut **tx)
            .await?;
            ensure!(
                usize::try_from(running_count).unwrap_or(usize::MAX)
                    < input.floors.max_active_experiments,
                "max_active_experiments_reached"
            );
            let layer_busy: i64 = sql::query_scalar(
                        "SELECT COUNT(*) FROM experiments WHERE owner_user_id = $1 AND layer = $2 AND state = 'running'",
                    )
                    .bind(&input.owner_user_id)
                    .bind(exp.layer.as_str())
                    .fetch_one(&mut **tx)
                    .await?;
            ensure!(layer_busy == 0, "layer_already_has_running_experiment");
            if prop.transition_action == ProposalAction::Start {
                sql::query(
                            "UPDATE experiments \
                             SET state = 'running', revision = $1, started_at_ms = COALESCE(started_at_ms, $2), \
                                 updated_at_ms = $2, halt_reason = NULL \
                             WHERE id = $3 AND revision = $4",
                        )
                        .bind(next_rev)
                        .bind(ts)
                        .bind(&exp.id)
                        .bind(exp.revision)
                        .execute(&mut **tx)
                        .await?;
            } else {
                sql::query(
                            "UPDATE experiments \
                             SET state = 'running', revision = $1, updated_at_ms = $2, halt_reason = NULL \
                             WHERE id = $3 AND revision = $4",
                        )
                        .bind(next_rev)
                        .bind(ts)
                        .bind(&exp.id)
                        .bind(exp.revision)
                        .execute(&mut **tx)
                        .await?;
            }
        }
        ProposalAction::Conclude => {
            ensure!(
                matches!(
                    exp.state,
                    ExperimentState::Running | ExperimentState::Paused
                ),
                "invalid_state_transition"
            );
            let winner = payload
                .get("winner_arm")
                .and_then(Value::as_str)
                .map(str::to_owned);
            sql::query(
                "UPDATE experiments \
                         SET state = 'concluded', revision = $1, winner_arm = $2, \
                             concluded_at_ms = $3, updated_at_ms = $3 \
                         WHERE id = $4 AND revision = $5",
            )
            .bind(next_rev)
            .bind(winner.as_deref())
            .bind(ts)
            .bind(&exp.id)
            .bind(exp.revision)
            .execute(&mut **tx)
            .await?;
        }
        ProposalAction::ClearSafetyFence => {
            ensure!(
                exp.state == ExperimentState::HaltedSafety || exp.safety_fenced,
                "experiment_not_safety_fenced"
            );
            sql::query(
                        "UPDATE experiments \
                         SET state = 'paused', safety_fenced = 0, fenced_capability_json = NULL, \
                             halt_reason = 'safety_fence_cleared', revision = $1, updated_at_ms = $2 \
                         WHERE id = $3 AND revision = $4",
                    )
                    .bind(next_rev)
                    .bind(ts)
                    .bind(&exp.id)
                    .bind(exp.revision)
                    .execute(&mut **tx)
                    .await?;
        }
        ProposalAction::SetWeights => {
            anyhow::bail!("fixed_allocation_only_in_v1");
        }
    }
    Ok(())
}

async fn replay_proposal(
    mut tx: sqlx::Transaction<'_, sqlx::Sqlite>,
    input: &CommitProposalInput,
    row: &sqlx::sqlite::SqliteRow,
) -> Result<(ExperimentRecord, ExperimentProposalRecord)> {
    let prop = decode_proposal_row_sqlite(row)?;
    ensure!(
        prop.proposal_id == input.proposal_id,
        "operation_id_conflict"
    );
    let exp_row: sqlx::sqlite::SqliteRow = sql::query(
                        "SELECT id, owner_user_id, name, description, layer, state, revision, \
                         spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                         halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                         FROM experiments WHERE id = $1 AND owner_user_id = $2",
                    )
                    .bind(&prop.experiment_id)
                    .bind(&input.owner_user_id)
                    .fetch_one(&mut *tx)
                    .await?;
    sql::commit(tx).await?;
    Ok((decode_experiment_row_sqlite(&exp_row)?, prop))
}

impl SqliteStorage {
    pub(super) async fn create_experiment_proposal(
        &self,
        input: &CreateProposalInput,
    ) -> Result<ExperimentProposalRecord> {
        let ts = now_ms();
        let mut tx = sql::labeled_begin(
            &self.pool,
            "BEGIN IMMEDIATE",
            "experiments::create_experiment_proposal",
        )
        .await?;
        let exp_row: Option<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
        )
        .bind(&input.experiment_id)
        .bind(&input.owner_user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let exp = exp_row
            .map(|r| decode_experiment_row_sqlite(&r))
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("not_found"))?;
        ensure!(exp.revision == input.expected_revision, "revision_conflict");
        ensure!(exp.spec_sha256 == input.spec_sha256, "spec_digest_mismatch");

        sql::query(
                    "INSERT INTO experiment_proposals \
                     (proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                      transition_action, payload_json, proposer_kind, proposer_session_id, \
                      origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                      created_at_ms, resolved_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, 'pending', NULL, NULL, NULL, $11, NULL)",
                )
                .bind(&input.proposal_id)
                .bind(&input.experiment_id)
                .bind(&input.owner_user_id)
                .bind(input.expected_revision)
                .bind(&input.spec_sha256)
                .bind(input.transition_action.as_str())
                .bind(&input.payload_json)
                .bind(input.proposer_kind.as_str())
                .bind(input.proposer_session_id.as_deref())
                .bind(&input.origin_principal_json)
                .bind(ts)
                .execute(&mut *tx)
                .await?;

        insert_audit_tx_sqlite(
            &mut tx,
            &input.experiment_id,
            input.proposer_kind,
            input.proposer_session_id.as_deref(),
            &input.origin_principal_json,
            None,
            Some(exp.revision),
            exp.revision,
            &format!("propose_{}", input.transition_action.as_str()),
            &json!({"proposal_id": input.proposal_id, "spec_sha256": input.spec_sha256})
                .to_string(),
            "",
            ts,
        )
        .await?;

        let row: sqlx::sqlite::SqliteRow = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE proposal_id = $1",
        )
        .bind(&input.proposal_id)
        .fetch_one(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        decode_proposal_row_sqlite(&row)
    }

    pub(super) async fn list_experiment_proposals(
        &self,
        owner_user_id: &str,
        experiment_id: Option<&str>,
        state_filter: Option<ProposalState>,
    ) -> Result<Vec<ExperimentProposalRecord>> {
        let rows: Vec<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals \
                     WHERE owner_user_id = $1 \
                       AND ($2 IS NULL OR experiment_id = $2) \
                       AND ($3 IS NULL OR state = $3) \
                     ORDER BY created_at_ms DESC",
        )
        .bind(owner_user_id)
        .bind(experiment_id)
        .bind(state_filter.map(ProposalState::as_str))
        .fetch_all(&self.pool)
        .await?;
        rows.iter().map(decode_proposal_row_sqlite).collect()
    }

    /// Atomically verify and commit an approval-bound transition proposal
    /// with crash-recovery receipt idempotency in ONE transaction.
    pub(super) async fn commit_experiment_proposal(
        &self,
        input: &CommitProposalInput,
    ) -> Result<(ExperimentRecord, ExperimentProposalRecord)> {
        let ts = now_ms();
        let mut tx = sql::labeled_begin(
            &self.pool,
            "BEGIN IMMEDIATE",
            "experiments::commit_experiment_proposal",
        )
        .await?;

        let replay_row: Option<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE operation_id = $1 AND owner_user_id = $2",
        )
        .bind(&input.operation_id)
        .bind(&input.owner_user_id)
        .fetch_optional(&mut *tx)
        .await?;
        if let Some(r) = replay_row {
            return replay_proposal(tx, input, &r).await;
        }

        let prop_row: Option<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE proposal_id = $1 AND owner_user_id = $2",
        )
        .bind(&input.proposal_id)
        .bind(&input.owner_user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let prop = prop_row
            .map(|r| decode_proposal_row_sqlite(&r))
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("proposal_not_found"))?;
        ensure!(prop.state == ProposalState::Pending, "proposal_not_pending");

        let exp_row: Option<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
        )
        .bind(&prop.experiment_id)
        .bind(&input.owner_user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let exp = exp_row
            .map(|r| decode_experiment_row_sqlite(&r))
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("not_found"))?;
        ensure!(exp.revision == prop.expected_revision, "revision_conflict");
        ensure!(exp.spec_sha256 == prop.spec_sha256, "spec_digest_mismatch");

        let next_rev = exp.revision + 1;
        apply_proposal_transition_tx_sqlite(&mut tx, &exp, &prop, input, next_rev, ts).await?;

        sql::query(
                    "INSERT INTO experiment_revisions (experiment_id, revision, spec_sha256, spec_json, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(&exp.id)
                .bind(next_rev)
                .bind(&exp.spec_sha256)
                .bind(&exp.spec_json)
                .bind(ts)
                .execute(&mut *tx)
                .await?;

        let receipt = json!({
            "status": "committed",
            "proposal_id": prop.proposal_id,
            "experiment_id": exp.id,
            "action": prop.transition_action.as_str(),
            "before_revision": exp.revision,
            "after_revision": next_rev,
            "spec_sha256": exp.spec_sha256,
            "operation_id": input.operation_id,
            "committed_at_ms": ts,
        })
        .to_string();

        let updated_prop = sql::query(
            "UPDATE experiment_proposals \
                     SET state = 'committed', approver_kind = $1, operation_id = $2, \
                         receipt_json = $3, resolved_at_ms = $4 \
                     WHERE proposal_id = $5 AND state = 'pending'",
        )
        .bind(input.approver_kind.as_str())
        .bind(&input.operation_id)
        .bind(&receipt)
        .bind(ts)
        .bind(&prop.proposal_id)
        .execute(&mut *tx)
        .await?;
        ensure!(updated_prop.rows_affected() == 1, "proposal_not_pending");

        insert_audit_tx_sqlite(
            &mut tx,
            &exp.id,
            input.approver_kind,
            None,
            &prop.origin_principal_json,
            Some(&input.operation_id),
            Some(exp.revision),
            next_rev,
            &format!("commit_{}", prop.transition_action.as_str()),
            &receipt,
            &input.reason,
            ts,
        )
        .await?;

        let new_exp_row: sqlx::sqlite::SqliteRow = sql::query(
            "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1",
        )
        .bind(&exp.id)
        .fetch_one(&mut *tx)
        .await?;
        let new_prop_row: sqlx::sqlite::SqliteRow = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE proposal_id = $1",
        )
        .bind(&prop.proposal_id)
        .fetch_one(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        Ok((
            decode_experiment_row_sqlite(&new_exp_row)?,
            decode_proposal_row_sqlite(&new_prop_row)?,
        ))
    }

    pub(super) async fn reject_experiment_proposal(
        &self,
        owner_user_id: &str,
        proposal_id: &str,
        approver_kind: ExperimentActorKind,
        reason: &str,
    ) -> Result<ExperimentProposalRecord> {
        let ts = now_ms();
        let mut tx = sql::labeled_begin(
            &self.pool,
            "BEGIN IMMEDIATE",
            "experiments::reject_experiment_proposal",
        )
        .await?;
        let prop_row: Option<sqlx::sqlite::SqliteRow> = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE proposal_id = $1 AND owner_user_id = $2",
        )
        .bind(proposal_id)
        .bind(owner_user_id)
        .fetch_optional(&mut *tx)
        .await?;
        let prop = prop_row
            .map(|r| decode_proposal_row_sqlite(&r))
            .transpose()?
            .ok_or_else(|| anyhow::anyhow!("proposal_not_found"))?;
        ensure!(prop.state == ProposalState::Pending, "proposal_not_pending");

        let receipt = json!({
            "status": "rejected",
            "proposal_id": proposal_id,
            "reason": reason,
            "rejected_at_ms": ts,
        })
        .to_string();
        sql::query(
                    "UPDATE experiment_proposals \
                     SET state = 'rejected', approver_kind = $1, receipt_json = $2, resolved_at_ms = $3 \
                     WHERE proposal_id = $4 AND state = 'pending'",
                )
                .bind(approver_kind.as_str())
                .bind(&receipt)
                .bind(ts)
                .bind(proposal_id)
                .execute(&mut *tx)
                .await?;

        insert_audit_tx_sqlite(
            &mut tx,
            &prop.experiment_id,
            approver_kind,
            None,
            &prop.origin_principal_json,
            None,
            Some(prop.expected_revision),
            prop.expected_revision,
            "reject_proposal",
            &receipt,
            reason,
            ts,
        )
        .await?;

        let row: sqlx::sqlite::SqliteRow = sql::query(
            "SELECT proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                     transition_action, payload_json, proposer_kind, proposer_session_id, \
                     origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                     created_at_ms, resolved_at_ms \
                     FROM experiment_proposals WHERE proposal_id = $1",
        )
        .bind(proposal_id)
        .fetch_one(&mut *tx)
        .await?;
        sql::commit(tx).await?;
        decode_proposal_row_sqlite(&row)
    }
}
