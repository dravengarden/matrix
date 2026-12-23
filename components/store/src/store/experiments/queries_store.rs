//! `Store` public dispatch facade for experiment CRUD, proposals, assignments,
//! safety fences, call-fact ingestion, and live metrics reporting.

#![allow(clippy::too_many_arguments)]

use crate::store::observed_sql as sql;
use anyhow::Result;
use serde_json::Value;

use super::ledger::Definition;
use super::ledger_changes::Asker;
use super::queries::{CommitProposalInput, CreateProposalInput, ExperimentMetricsReport, now_ms};
use super::types::{
    AssignmentSource, ExperimentActorKind, ExperimentAuditRecord, ExperimentDecisionSnapshotRecord,
    ExperimentLayer, ExperimentMcpCallFact, ExperimentPolicyFloors, ExperimentProposalRecord,
    ExperimentRecord, ExperimentRevisionRecord, ExperimentSpec, ExperimentState, ExposureState,
    FactBatchIngestResult, ProposalState, SessionExperimentAdmission,
    SessionExperimentAssignmentRecord, salted_owner_hash,
};
use crate::store::{LedgerUnavailable, StorageBackend, Store, ledger_place::Stay};

impl Store {
    pub async fn create_experiment(
        &self,
        owner_user_id: &str,
        spec: &ExperimentSpec,
        floors: ExperimentPolicyFloors,
        actor_kind: ExperimentActorKind,
        actor_session_id: Option<&str>,
        origin_principal_json: &str,
        operation_id: Option<&str>,
        reason: &str,
    ) -> Result<ExperimentRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            self.settle_deletions(home).await?;
            let changed = home
                .create_experiment(
                    owner_user_id,
                    spec,
                    floors,
                    Asker::new(
                        actor_kind,
                        actor_session_id,
                        origin_principal_json,
                        operation_id,
                        reason,
                    ),
                )
                .await?;
            self.copy_definitions(home).await;
            return Ok(changed);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.create_experiment(
                    owner_user_id,
                    spec,
                    floors,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.create_experiment(
                    owner_user_id,
                    spec,
                    floors,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
        }
    }

    pub async fn update_experiment_draft(
        &self,
        owner_user_id: &str,
        expected_revision: i64,
        spec: &ExperimentSpec,
        floors: ExperimentPolicyFloors,
        actor_kind: ExperimentActorKind,
        actor_session_id: Option<&str>,
        origin_principal_json: &str,
        operation_id: Option<&str>,
        reason: &str,
    ) -> Result<ExperimentRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let changed = home
                .update_draft(
                    owner_user_id,
                    expected_revision,
                    spec,
                    floors,
                    Asker::new(
                        actor_kind,
                        actor_session_id,
                        origin_principal_json,
                        operation_id,
                        reason,
                    ),
                )
                .await?;
            self.copy_definitions(home).await;
            return Ok(changed);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.update_experiment_draft(
                    owner_user_id,
                    expected_revision,
                    spec,
                    floors,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.update_experiment_draft(
                    owner_user_id,
                    expected_revision,
                    spec,
                    floors,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
        }
    }

    /// Declarative upsert for CLI `cowboy experiments apply`: creates a new draft
    /// if absent, or updates an existing draft if still in `draft`.
    pub async fn apply_experiment_spec(
        &self,
        owner_user_id: &str,
        spec: &ExperimentSpec,
        floors: ExperimentPolicyFloors,
        actor_kind: ExperimentActorKind,
        origin_principal_json: &str,
        reason: &str,
    ) -> Result<ExperimentRecord> {
        if let Some(existing) = self.get_experiment(owner_user_id, &spec.id).await? {
            self.update_experiment_draft(
                owner_user_id,
                existing.revision,
                spec,
                floors,
                actor_kind,
                None,
                origin_principal_json,
                None,
                reason,
            )
            .await
        } else {
            self.create_experiment(
                owner_user_id,
                spec,
                floors,
                actor_kind,
                None,
                origin_principal_json,
                None,
                reason,
            )
            .await
        }
    }

    pub async fn get_experiment(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
    ) -> Result<Option<ExperimentRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return Ok(home
                .definition(owner_user_id, experiment_id)
                .await?
                .map(|row| row.record));
        }
        match &self.backend {
            StorageBackend::Postgres(db) => db.get_experiment(owner_user_id, experiment_id).await,
            StorageBackend::Sqlite(db) => db.get_experiment(owner_user_id, experiment_id).await,
        }
    }

    pub async fn get_experiment_revision(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        revision: i64,
    ) -> Result<Option<ExperimentRevisionRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home.revision(owner_user_id, experiment_id, revision).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.get_experiment_revision(owner_user_id, experiment_id, revision)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.get_experiment_revision(owner_user_id, experiment_id, revision)
                    .await
            }
        }
    }

    pub async fn list_experiments(
        &self,
        owner_user_id: &str,
        state_filter: Option<ExperimentState>,
        layer_filter: Option<ExperimentLayer>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<ExperimentRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let rows = home
                .experiments(Some(owner_user_id), state_filter, layer_filter)
                .await?;
            return Ok(rows
                .into_iter()
                .skip(offset)
                .take(limit.clamp(1, 200))
                .collect());
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_experiments(owner_user_id, state_filter, layer_filter, limit, offset)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.list_experiments(owner_user_id, state_filter, layer_filter, limit, offset)
                    .await
            }
        }
    }

    pub async fn list_running_experiments_all_owners(&self) -> Result<Vec<ExperimentRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home
                .experiments(None, Some(ExperimentState::Running), None)
                .await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => db.list_running_experiments_all_owners().await,
            StorageBackend::Sqlite(db) => db.list_running_experiments_all_owners().await,
        }
    }

    pub async fn list_experiment_audit_log(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        limit: usize,
    ) -> Result<Vec<ExperimentAuditRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let mut rows = home.audit(owner_user_id, experiment_id).await?;
            rows.truncate(limit.clamp(1, 200));
            return Ok(rows);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_experiment_audit_log(owner_user_id, experiment_id, limit)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.list_experiment_audit_log(owner_user_id, experiment_id, limit)
                    .await
            }
        }
    }

    pub async fn create_experiment_proposal(
        &self,
        input: &CreateProposalInput,
    ) -> Result<ExperimentProposalRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home.propose(input).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => db.create_experiment_proposal(input).await,
            StorageBackend::Sqlite(db) => db.create_experiment_proposal(input).await,
        }
    }

    pub async fn list_experiment_proposals(
        &self,
        owner_user_id: &str,
        experiment_id: Option<&str>,
        state_filter: Option<ProposalState>,
    ) -> Result<Vec<ExperimentProposalRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home
                .proposals(owner_user_id, experiment_id, state_filter)
                .await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_experiment_proposals(owner_user_id, experiment_id, state_filter)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.list_experiment_proposals(owner_user_id, experiment_id, state_filter)
                    .await
            }
        }
    }

    pub async fn commit_experiment_proposal(
        &self,
        input: &CommitProposalInput,
    ) -> Result<(ExperimentRecord, ExperimentProposalRecord)> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let changed = home.commit(input).await?;
            self.copy_definitions(home).await;
            return Ok(changed);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => db.commit_experiment_proposal(input).await,
            StorageBackend::Sqlite(db) => db.commit_experiment_proposal(input).await,
        }
    }

    pub async fn reject_experiment_proposal(
        &self,
        owner_user_id: &str,
        proposal_id: &str,
        approver_kind: ExperimentActorKind,
        reason: &str,
    ) -> Result<ExperimentProposalRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home
                .reject(owner_user_id, proposal_id, approver_kind, reason)
                .await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.reject_experiment_proposal(owner_user_id, proposal_id, approver_kind, reason)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.reject_experiment_proposal(owner_user_id, proposal_id, approver_kind, reason)
                    .await
            }
        }
    }

    pub async fn pause_experiment(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        expected_revision: Option<i64>,
        actor_kind: ExperimentActorKind,
        actor_session_id: Option<&str>,
        origin_principal_json: &str,
        operation_id: Option<&str>,
        reason: &str,
    ) -> Result<ExperimentRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let changed = home
                .pause(
                    owner_user_id,
                    experiment_id,
                    expected_revision,
                    Asker::new(
                        actor_kind,
                        actor_session_id,
                        origin_principal_json,
                        operation_id,
                        reason,
                    ),
                )
                .await?;
            self.copy_definitions(home).await;
            return Ok(changed);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.pause_experiment(
                    owner_user_id,
                    experiment_id,
                    expected_revision,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.pause_experiment(
                    owner_user_id,
                    experiment_id,
                    expected_revision,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    reason,
                )
                .await
            }
        }
    }

    pub async fn halt_experiment_safety(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        fenced_capability: &Value,
        actor_kind: ExperimentActorKind,
        actor_session_id: Option<&str>,
        origin_principal_json: &str,
        reason: &str,
    ) -> Result<ExperimentRecord> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let changed = home
                .halt(
                    owner_user_id,
                    experiment_id,
                    fenced_capability,
                    Asker::new(
                        actor_kind,
                        actor_session_id,
                        origin_principal_json,
                        None,
                        reason,
                    ),
                )
                .await?;
            self.copy_definitions(home).await;
            return Ok(changed);
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.halt_experiment_safety(
                    owner_user_id,
                    experiment_id,
                    fenced_capability,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    reason,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.halt_experiment_safety(
                    owner_user_id,
                    experiment_id,
                    fenced_capability,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    reason,
                )
                .await
            }
        }
    }

    /// The assignments of a session, oldest first, from committed state. An empty
    /// list means that it has none. An error means that this is not known, and
    /// must not be read as none.
    pub async fn list_session_experiment_assignments(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        let place = self.experiments_place().await?;
        let assignments: Vec<SessionExperimentAssignmentRecord> = match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_session_experiment_assignments(session_id).await
            }
            StorageBackend::Sqlite(db) => db.list_session_experiment_assignments(session_id).await,
        }?;
        match place.home() {
            Some(home) => home.fenced(assignments).await,
            None => Ok(assignments),
        }
    }

    /// The assignments as the transaction that created the session wrote them.
    async fn main_assignments(
        &self,
        session_id: &str,
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_session_experiment_assignments(session_id).await
            }
            StorageBackend::Sqlite(db) => db.list_session_experiment_assignments(session_id).await,
        }
    }

    /// Atomically load the effective assigned experiment row and safety-fence
    /// status for `(session_id, layer)` in a single SQL query (eliminating any
    /// TOCTOU window between fence checks and assignment reads).
    pub async fn effective_session_experiment_admission(
        &self,
        session_id: &str,
        layer: ExperimentLayer,
    ) -> Result<SessionExperimentAdmission> {
        use sqlx::Row as _;
        const SQL: &str = "SELECT a.session_id, a.session_created_at_ms, a.agent_no, a.experiment_id, \
             a.experiment_revision, a.layer, a.arm_id, a.assignment_prob_bps, \
             a.assignment_source, a.exposure_state, a.ineligible_reason, \
             a.resolved_target_json, a.assigned_at_ms, \
             e.safety_fenced AS exp_safety_fenced, e.state AS exp_state \
             FROM session_experiment_assignments a \
             JOIN experiments e ON e.id = a.experiment_id \
             WHERE a.session_id = $1 AND a.layer = $2 AND a.arm_id IS NOT NULL \
             ORDER BY a.assigned_at_ms DESC";
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let assignments = self.main_assignments(session_id).await?;
            return home.admission(&assignments, layer).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                let rows: Vec<sqlx::postgres::PgRow> = sql::query(SQL)
                    .bind(session_id)
                    .bind(layer.as_str())
                    .fetch_all(&db.pool)
                    .await?;
                let mut active: Option<SessionExperimentAssignmentRecord> = None;
                for row in &rows {
                    let rec = super::queries::decode_assignment_row_pg(row)?;
                    let exp_safety_fenced: i32 = row.try_get("exp_safety_fenced")?;
                    let exp_state: String = row.try_get("exp_state")?;
                    if exp_safety_fenced != 0
                        || exp_state == ExperimentState::HaltedSafety.as_str()
                        || rec.exposure_state == ExposureState::Fenced
                    {
                        return Ok(SessionExperimentAdmission::Fenced);
                    }
                    if active.is_none() {
                        active = Some(rec);
                    }
                }
                Ok(active.map_or(
                    SessionExperimentAdmission::Unassigned,
                    SessionExperimentAdmission::Active,
                ))
            }
            StorageBackend::Sqlite(db) => {
                let rows: Vec<sqlx::sqlite::SqliteRow> = sql::query(SQL)
                    .bind(session_id)
                    .bind(layer.as_str())
                    .fetch_all(&db.pool)
                    .await?;
                let mut active: Option<SessionExperimentAssignmentRecord> = None;
                for row in &rows {
                    let rec = super::queries::decode_assignment_row_sqlite(row)?;
                    let exp_safety_fenced: i32 = row.try_get("exp_safety_fenced")?;
                    let exp_state: String = row.try_get("exp_state")?;
                    if exp_safety_fenced != 0
                        || exp_state == ExperimentState::HaltedSafety.as_str()
                        || rec.exposure_state == ExposureState::Fenced
                    {
                        return Ok(SessionExperimentAdmission::Fenced);
                    }
                    if active.is_none() {
                        active = Some(rec);
                    }
                }
                Ok(active.map_or(
                    SessionExperimentAdmission::Unassigned,
                    SessionExperimentAdmission::Active,
                ))
            }
        }
    }

    /// Load all active (non-ineligible) experiment assignments matching each
    /// session's current incarnation, used by `startup_restore` to hydrate
    /// `Hub::session_experiment_overrides` after a Controller restart.
    pub async fn list_active_session_experiment_assignments(
        &self,
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        // A start must not fail on this. The copy in the main Store has every
        // fence up to the last change, and each use of an assignment asks the
        // ledger again.
        let place = self.experiments_place().await;
        if let Err(error) = &place {
            tracing::error!(
                error = format!("{error:#}"),
                "the assignments come from the copy in the main Store"
            );
        }
        let assignments: Vec<SessionExperimentAssignmentRecord> = match &self.backend {
            StorageBackend::Postgres(db) => {
                let rows: Vec<sqlx::postgres::PgRow> = sql::query(
                    "SELECT a.session_id, a.session_created_at_ms, a.agent_no, a.experiment_id, \
                     a.experiment_revision, a.layer, a.arm_id, a.assignment_prob_bps, \
                     a.assignment_source, a.exposure_state, a.ineligible_reason, \
                     a.resolved_target_json, a.assigned_at_ms \
                     FROM session_experiment_assignments a \
                     JOIN sessions s \
                       ON s.id = a.session_id \
                      AND a.session_created_at_ms = round(extract(epoch FROM s.created_at) * 1000)::bigint \
                     WHERE a.arm_id IS NOT NULL \
                     ORDER BY a.session_id ASC, a.assigned_at_ms ASC, a.layer ASC",
                )
                .fetch_all(&db.pool)
                .await?;
                rows.iter()
                    .map(super::queries::decode_assignment_row_pg)
                    .collect::<Result<Vec<_>>>()
            }
            StorageBackend::Sqlite(db) => {
                let rows: Vec<sqlx::sqlite::SqliteRow> = sql::query(
                    "SELECT a.session_id, a.session_created_at_ms, a.agent_no, a.experiment_id, \
                     a.experiment_revision, a.layer, a.arm_id, a.assignment_prob_bps, \
                     a.assignment_source, a.exposure_state, a.ineligible_reason, \
                     a.resolved_target_json, a.assigned_at_ms \
                     FROM session_experiment_assignments a \
                     JOIN sessions s \
                       ON s.id = a.session_id \
                      AND a.session_created_at_ms = s.created_at_ms \
                     WHERE a.arm_id IS NOT NULL \
                     ORDER BY a.session_id ASC, a.assigned_at_ms ASC, a.layer ASC",
                )
                .fetch_all(&db.pool)
                .await?;
                rows.iter()
                    .map(super::queries::decode_assignment_row_sqlite)
                    .collect::<Result<Vec<_>>>()
            }
        }?;
        let Some(home) = place.as_ref().ok().and_then(Stay::home) else {
            return Ok(assignments);
        };
        match home.fenced(assignments.clone()).await {
            Err(error) if error.is::<LedgerUnavailable>() => {
                tracing::error!(%error, "the assignments come from the copy in the main Store");
                Ok(assignments)
            }
            fenced => fenced,
        }
    }

    pub async fn list_experiment_assignments(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        arm_filter: Option<&str>,
        source_filter: Option<AssignmentSource>,
        limit: usize,
        offset: usize,
    ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
        let place = self.experiments_place().await?;
        let assignments: Vec<SessionExperimentAssignmentRecord> = match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_experiment_assignments(
                    owner_user_id,
                    experiment_id,
                    arm_filter,
                    source_filter,
                    limit,
                    offset,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.list_experiment_assignments(
                    owner_user_id,
                    experiment_id,
                    arm_filter,
                    source_filter,
                    limit,
                    offset,
                )
                .await
            }
        }?;
        match place.home() {
            Some(home) => home.fenced(assignments).await,
            None => Ok(assignments),
        }
    }

    pub async fn mark_session_assignment_exposed(
        &self,
        session_id: &str,
        session_created_at_ms: i64,
        experiment_id: &str,
    ) -> Result<bool> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let mut assignments = self.main_assignments(session_id).await?;
            assignments.retain(|row| {
                row.session_created_at_ms == session_created_at_ms
                    && row.experiment_id == experiment_id
            });
            // A fenced assignment keeps its state.
            let assignments = home.fenced(assignments).await?;
            if assignments
                .iter()
                .all(|row| row.exposure_state == ExposureState::Fenced)
            {
                return Ok(false);
            }
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.update_assignment_exposure(
                    session_id,
                    session_created_at_ms,
                    experiment_id,
                    ExposureState::Exposed,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.update_assignment_exposure(
                    session_id,
                    session_created_at_ms,
                    experiment_id,
                    ExposureState::Exposed,
                )
                .await
            }
        }
    }

    pub async fn mark_session_assignment_unexposed(
        &self,
        session_id: &str,
        session_created_at_ms: i64,
        experiment_id: &str,
    ) -> Result<bool> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let mut assignments = self.main_assignments(session_id).await?;
            assignments.retain(|row| {
                row.session_created_at_ms == session_created_at_ms
                    && row.experiment_id == experiment_id
            });
            // A fenced assignment keeps its state.
            let assignments = home.fenced(assignments).await?;
            if assignments
                .iter()
                .all(|row| row.exposure_state == ExposureState::Fenced)
            {
                return Ok(false);
            }
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.update_assignment_exposure(
                    session_id,
                    session_created_at_ms,
                    experiment_id,
                    ExposureState::AssignedUnexposed,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.update_assignment_exposure(
                    session_id,
                    session_created_at_ms,
                    experiment_id,
                    ExposureState::AssignedUnexposed,
                )
                .await
            }
        }
    }

    pub async fn active_safety_fences_for_session(
        &self,
        session_id: &str,
        layer: ExperimentLayer,
    ) -> Result<Vec<(String, Option<String>)>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let assignments = self.main_assignments(session_id).await?;
            return home.fences(&assignments, layer).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.active_safety_fences_for_session(session_id, layer).await
            }
            StorageBackend::Sqlite(db) => {
                db.active_safety_fences_for_session(session_id, layer).await
            }
        }
    }

    pub async fn any_session_enrolled_in_layer(
        &self,
        lineage_session_ids: &[String],
        layer: ExperimentLayer,
    ) -> Result<bool> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.any_session_enrolled_in_layer(lineage_session_ids, layer)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.any_session_enrolled_in_layer(lineage_session_ids, layer)
                    .await
            }
        }
    }

    pub async fn insert_experiment_mcp_call_facts_batch(
        &self,
        facts: &[ExperimentMcpCallFact],
    ) -> Result<FactBatchIngestResult> {
        match &self.backend {
            StorageBackend::Postgres(db) => db.insert_experiment_mcp_call_facts_batch(facts).await,
            StorageBackend::Sqlite(db) => db.insert_experiment_mcp_call_facts_batch(facts).await,
        }
    }

    pub async fn prune_experiment_mcp_call_facts(&self, retention_days: i64) -> Result<u64> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.prune_experiment_mcp_call_facts(retention_days).await
            }
            StorageBackend::Sqlite(db) => db.prune_experiment_mcp_call_facts(retention_days).await,
        }
    }

    pub async fn insert_experiment_decision_snapshot(
        &self,
        snap: &ExperimentDecisionSnapshotRecord,
    ) -> Result<()> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            return home.add_snapshot(snap).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => db.insert_experiment_decision_snapshot(snap).await,
            StorageBackend::Sqlite(db) => db.insert_experiment_decision_snapshot(snap).await,
        }
    }

    pub async fn list_experiment_decision_snapshots(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
    ) -> Result<Vec<ExperimentDecisionSnapshotRecord>> {
        let place = self.experiments_place().await?;
        if let Some(home) = place.home() {
            let hash = salted_owner_hash(owner_user_id, experiment_id);
            return home.snapshots(experiment_id, &hash).await;
        }
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.list_experiment_decision_snapshots(owner_user_id, experiment_id)
                    .await
            }
            StorageBackend::Sqlite(db) => {
                db.list_experiment_decision_snapshots(owner_user_id, experiment_id)
                    .await
            }
        }
    }

    pub async fn compute_experiment_metrics_report(
        &self,
        owner_user_id: &str,
        experiment_id: &str,
        mode: &str,
        provider_filter: Option<&str>,
        floors: ExperimentPolicyFloors,
        facts_loss_detected: bool,
        cutoff_ms: Option<i64>,
    ) -> Result<ExperimentMetricsReport> {
        let place = self.experiments_place().await?;
        let definition = match place.home() {
            Some(home) => home.definition(owner_user_id, experiment_id).await?,
            None => match &self.backend {
                StorageBackend::Postgres(db) => {
                    db.get_experiment(owner_user_id, experiment_id).await?
                }
                StorageBackend::Sqlite(db) => {
                    db.get_experiment(owner_user_id, experiment_id).await?
                }
            }
            .map(Definition::in_main),
        }
        .ok_or_else(|| anyhow::anyhow!("not_found"))?;
        let cutoff = cutoff_ms.unwrap_or_else(now_ms);
        match &self.backend {
            StorageBackend::Postgres(db) => {
                db.compute_experiment_metrics_report(
                    definition,
                    mode,
                    provider_filter,
                    floors,
                    facts_loss_detected,
                    cutoff,
                )
                .await
            }
            StorageBackend::Sqlite(db) => {
                db.compute_experiment_metrics_report(
                    definition,
                    mode,
                    provider_filter,
                    floors,
                    facts_loss_detected,
                    cutoff,
                )
                .await
            }
        }
    }

    #[cfg(any(test, feature = "test-support"))]
    pub async fn overwrite_session_experiment_target_json_for_test(
        &self,
        session_id: &str,
        resolved_target_json: &str,
    ) -> Result<()> {
        const SQL: &str = "UPDATE session_experiment_assignments SET resolved_target_json = $1 WHERE session_id = $2";
        match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query(SQL)
                    .bind(resolved_target_json)
                    .bind(session_id)
                    .execute(&db.pool)
                    .await?;
            }
            StorageBackend::Sqlite(db) => {
                sql::query(SQL)
                    .bind(resolved_target_json)
                    .bind(session_id)
                    .execute(&db.pool)
                    .await?;
            }
        }
        Ok(())
    }
}
