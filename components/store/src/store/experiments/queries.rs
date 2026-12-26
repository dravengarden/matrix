//! SQLite and PostgreSQL durable storage queries, atomic session-creation
//! enrollment, approval-bound transition transactions, deduplicated call-fact
//! ingestion, and pre-aggregated metrics reporting for experiments.

#![allow(
    clippy::cast_possible_truncation,
    clippy::cast_precision_loss,
    clippy::cast_sign_loss,
    clippy::too_many_arguments,
    clippy::too_many_lines
)]

use crate::store::observed_sql as sql;
use std::collections::{BTreeMap, HashMap};

use anyhow::{Context as _, Result, ensure};
use serde_json::{Value, json};
use sqlx::Row as _;

use super::assignment::{NewSession, Question};
use super::ledger::Definition;
use super::queries_metrics::{
    CallAggState, RawFactRow, RawMetricsInputs, SessionTurnAgg, assemble_experiment_metrics_report,
    fold_call_fact_row,
};
use super::stats::GuardrailEvaluation;
use super::types::{
    AssignmentSource, ExperimentActorKind, ExperimentAuditRecord, ExperimentDecisionSnapshotRecord,
    ExperimentLayer, ExperimentMcpCallFact, ExperimentPolicyFloors, ExperimentProposalRecord,
    ExperimentRecord, ExperimentRevisionRecord, ExperimentSpec, ExperimentState, ExposureState,
    FactBatchIngestResult, ProposalAction, ProposalState, SessionEnrollmentInput,
    SessionExperimentAssignmentRecord, salted_owner_hash,
};
use crate::model::SessionMeta;
use crate::store::{PostgresStorage, SqliteStorage};

pub(super) fn now_ms() -> i64 {
    chrono::Utc::now().timestamp_millis()
}

/// Parameters for creating an approval-bound transition proposal.
#[derive(Debug, Clone)]
pub struct CreateProposalInput {
    pub proposal_id: String,
    pub experiment_id: String,
    pub owner_user_id: String,
    pub expected_revision: i64,
    pub spec_sha256: String,
    pub transition_action: ProposalAction,
    pub payload_json: String,
    pub proposer_kind: ExperimentActorKind,
    pub proposer_session_id: Option<String>,
    pub origin_principal_json: String,
}

/// Parameters for committing a pending proposal in one atomic transaction.
#[derive(Debug, Clone)]
pub struct CommitProposalInput {
    pub proposal_id: String,
    pub owner_user_id: String,
    pub approver_kind: ExperimentActorKind,
    pub operation_id: String,
    pub reason: String,
    pub floors: ExperimentPolicyFloors,
}

/// Complete live report returned by `experiments.metrics` and `cowboy experiments report`.
#[derive(Debug, Clone, serde::Serialize)]
pub struct ExperimentMetricsReport {
    pub experiment_id: String,
    pub revision: i64,
    pub state: ExperimentState,
    pub mode: String,
    pub analysis_version: String,
    pub cutoff_ms: i64,
    pub elapsed_days: f64,
    pub safety_fenced: bool,
    pub confirmed_safety_breaches: u64,
    pub telemetry_coverage: f64,
    pub facts_loss_detected: bool,
    pub decision: Value,
    pub arms: BTreeMap<String, Value>,
    pub cells: Vec<Value>,
    pub subagent_summary: Value,
    pub guardrail: GuardrailEvaluation,
    pub cohort_counts: Vec<Value>,
}

/// Sessions in one query. SQLite and PostgreSQL both take more parameters.
const SESSIONS: usize = 400;

/// Who takes part in an experiment, and in which layers.
struct Assigned {
    sessions: Vec<String>,
    layers: HashMap<(String, i64, i32), Vec<String>>,
}

impl Assigned {
    fn new(rows: Vec<(String, i64, i32, String)>) -> Self {
        let mut layers = HashMap::<_, Vec<String>>::new();
        let mut sessions: Vec<String> = Vec::new();
        for (session, created, agent, layer) in rows {
            sessions.push(session.clone());
            layers
                .entry((session, created, agent))
                .or_default()
                .push(layer);
        }
        sessions.sort_unstable();
        sessions.dedup();
        Self { sessions, layers }
    }

    fn pages(&self) -> impl Iterator<Item = &[String]> {
        self.sessions.chunks(SESSIONS)
    }

    fn of(&self, session: &str, created: i64, agent: i32) -> &[String] {
        let key = (session.to_owned(), created, agent);
        self.layers.get(&key).map_or(&[], Vec::as_slice)
    }

    fn has(&self, session: &str, created: i64, agent: i32) -> bool {
        !self.of(session, created, agent).is_empty()
    }

    /// A layer of one MCP server counts only the calls to that server.
    fn has_call(&self, row: &RawFactRow) -> bool {
        self.of(&row.session_id, row.session_created_at_ms, row.agent_no)
            .iter()
            .any(|layer| match layer.as_str() {
                "cowboy_mcp" => row.server == "cowboy",
                "matrix_mcp" => row.server == "matrix",
                _ => true,
            })
    }
}

fn placeholders(first: usize, count: usize) -> String {
    let all: Vec<_> = (first..first + count).map(|n| format!("${n}")).collect();
    all.join(",")
}

macro_rules! impl_experiments_backend {
    (
        $storage:ty,
        $db:ty,
        $row_ty:ty,
        $enroll_fn:ident,
        $insert_assign_fn:ident,
        $insert_audit_fn:ident,
        $dec_exp:ident,
        $dec_rev:ident,
        $dec_prop:ident,
        $dec_assign:ident,
        $dec_snap:ident,
        $dec_audit:ident,
        $sess_created_expr:literal,
        $owner_eq:literal,
        $begin:literal
    ) => {
        async fn $insert_assign_fn(
            tx: &mut sqlx::Transaction<'_, $db>,
            rec: &SessionExperimentAssignmentRecord,
        ) -> Result<()> {
            sql::query(
                "INSERT INTO session_experiment_assignments \
                 (session_id, session_created_at_ms, experiment_id, experiment_revision, layer, \
                  arm_id, assignment_prob_bps, assignment_source, exposure_state, ineligible_reason, \
                  resolved_target_json, assigned_at_ms, agent_no) \
                 SELECT $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, COALESCE((SELECT agent_no FROM session_agents WHERE session_id=$1 AND state='active'),1) \
                 WHERE NOT EXISTS (SELECT 1 FROM session_experiment_assignments WHERE session_id=$1 AND session_created_at_ms=$2 AND experiment_id=$3) \
                 ON CONFLICT (session_id, session_created_at_ms, agent_no, experiment_id) DO NOTHING",
            )
            .bind(&rec.session_id)
            .bind(rec.session_created_at_ms)
            .bind(&rec.experiment_id)
            .bind(rec.experiment_revision)
            .bind(rec.layer.as_str())
            .bind(rec.arm_id.as_deref())
            .bind(rec.assignment_prob_bps.map(i32::try_from).transpose()?)
            .bind(rec.assignment_source.as_str())
            .bind(rec.exposure_state.as_str())
            .bind(rec.ineligible_reason.as_deref())
            .bind(&rec.resolved_target_json)
            .bind(rec.assigned_at_ms)
            .execute(&mut **tx)
            .await
            .with_context(|| {
                format!(
                    "INSERT session_experiment_assignments session={} exp={}",
                    rec.session_id, rec.experiment_id
                )
            })?;
            Ok(())
        }

        pub(super) async fn $insert_audit_fn(
            tx: &mut sqlx::Transaction<'_, $db>,
            experiment_id: &str,
            actor_kind: ExperimentActorKind,
            actor_session_id: Option<&str>,
            origin_principal_json: &str,
            operation_id: Option<&str>,
            before_revision: Option<i64>,
            after_revision: i64,
            action: &str,
            change_summary_json: &str,
            reason: &str,
            ts_ms: i64,
        ) -> Result<()> {
            sql::query(
                "INSERT INTO experiment_audit_log \
                 (experiment_id, actor_kind, actor_session_id, origin_principal_json, operation_id, \
                  before_revision, after_revision, action, change_summary_json, reason, ts_ms) \
                 VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11)",
            )
            .bind(experiment_id)
            .bind(actor_kind.as_str())
            .bind(actor_session_id)
            .bind(origin_principal_json)
            .bind(operation_id)
            .bind(before_revision)
            .bind(after_revision)
            .bind(action)
            .bind(change_summary_json)
            .bind(reason)
            .bind(ts_ms)
            .execute(&mut **tx)
            .await?;
            Ok(())
        }

        pub(super) fn $dec_exp(row: &$row_ty) -> Result<ExperimentRecord> {
            let layer_raw: String = row.try_get("layer")?;
            let state_raw: String = row.try_get("state")?;
            let safety_fenced_raw: i32 = row.try_get("safety_fenced")?;
            Ok(ExperimentRecord {
                id: row.try_get("id")?,
                owner_user_id: row.try_get("owner_user_id")?,
                name: row.try_get("name")?,
                description: row.try_get("description")?,
                layer: ExperimentLayer::parse(&layer_raw)?,
                state: ExperimentState::parse(&state_raw)?,
                revision: row.try_get("revision")?,
                spec_sha256: row.try_get("spec_sha256")?,
                spec_json: row.try_get("spec_json")?,
                safety_fenced: safety_fenced_raw != 0,
                fenced_capability_json: row.try_get("fenced_capability_json")?,
                winner_arm: row.try_get("winner_arm")?,
                halt_reason: row.try_get("halt_reason")?,
                created_at_ms: row.try_get("created_at_ms")?,
                started_at_ms: row.try_get("started_at_ms")?,
                updated_at_ms: row.try_get("updated_at_ms")?,
                concluded_at_ms: row.try_get("concluded_at_ms")?,
            })
        }

        pub(super) fn $dec_rev(row: &$row_ty) -> Result<ExperimentRevisionRecord> {
            Ok(ExperimentRevisionRecord {
                experiment_id: row.try_get("experiment_id")?,
                revision: row.try_get("revision")?,
                spec_sha256: row.try_get("spec_sha256")?,
                spec_json: row.try_get("spec_json")?,
                created_at_ms: row.try_get("created_at_ms")?,
            })
        }

        pub(super) fn $dec_prop(row: &$row_ty) -> Result<ExperimentProposalRecord> {
            let action_raw: String = row.try_get("transition_action")?;
            let state_raw: String = row.try_get("state")?;
            Ok(ExperimentProposalRecord {
                proposal_id: row.try_get("proposal_id")?,
                experiment_id: row.try_get("experiment_id")?,
                owner_user_id: row.try_get("owner_user_id")?,
                expected_revision: row.try_get("expected_revision")?,
                spec_sha256: row.try_get("spec_sha256")?,
                transition_action: ProposalAction::parse(&action_raw)?,
                payload_json: row.try_get("payload_json")?,
                proposer_kind: row.try_get("proposer_kind")?,
                proposer_session_id: row.try_get("proposer_session_id")?,
                origin_principal_json: row.try_get("origin_principal_json")?,
                state: ProposalState::parse(&state_raw)?,
                approver_kind: row.try_get("approver_kind")?,
                operation_id: row.try_get("operation_id")?,
                receipt_json: row.try_get("receipt_json")?,
                created_at_ms: row.try_get("created_at_ms")?,
                resolved_at_ms: row.try_get("resolved_at_ms")?,
            })
        }

        pub(super) fn $dec_assign(row: &$row_ty) -> Result<SessionExperimentAssignmentRecord> {
            let layer_raw: String = row.try_get("layer")?;
            let source_raw: String = row.try_get("assignment_source")?;
            let exp_raw: String = row.try_get("exposure_state")?;
            Ok(SessionExperimentAssignmentRecord {
                agent_no: row.try_get("agent_no")?,
                session_id: row.try_get("session_id")?,
                session_created_at_ms: row.try_get("session_created_at_ms")?,
                experiment_id: row.try_get("experiment_id")?,
                experiment_revision: row.try_get("experiment_revision")?,
                layer: ExperimentLayer::parse(&layer_raw)?,
                arm_id: row.try_get("arm_id")?,
                assignment_prob_bps: row
                    .try_get::<Option<i32>, _>("assignment_prob_bps")?
                    .map(i64::from),
                assignment_source: AssignmentSource::parse(&source_raw)?,
                exposure_state: ExposureState::parse(&exp_raw)?,
                ineligible_reason: row.try_get("ineligible_reason")?,
                resolved_target_json: row.try_get("resolved_target_json")?,
                assigned_at_ms: row.try_get("assigned_at_ms")?,
            })
        }

        pub(super) fn $dec_snap(row: &$row_ty) -> Result<ExperimentDecisionSnapshotRecord> {
            Ok(ExperimentDecisionSnapshotRecord {
                snapshot_id: row.try_get("snapshot_id")?,
                experiment_id: row.try_get("experiment_id")?,
                owner_user_hash: row.try_get("owner_user_hash")?,
                experiment_revision: row.try_get("experiment_revision")?,
                analysis_version: row.try_get("analysis_version")?,
                cutoff_ms: row.try_get("cutoff_ms")?,
                cohort_counts_json: row.try_get("cohort_counts_json")?,
                missingness_json: row.try_get("missingness_json")?,
                srm_json: row.try_get("srm_json")?,
                stats_json: row.try_get("stats_json")?,
                verdict: row.try_get("verdict")?,
                reasons_json: row.try_get("reasons_json")?,
                created_at_ms: row.try_get("created_at_ms")?,
            })
        }

        pub(super) fn $dec_audit(row: &$row_ty) -> Result<ExperimentAuditRecord> {
            Ok(ExperimentAuditRecord {
                id: row.try_get("id")?,
                experiment_id: row.try_get("experiment_id")?,
                actor_kind: row.try_get("actor_kind")?,
                actor_session_id: row.try_get("actor_session_id")?,
                origin_principal_json: row.try_get("origin_principal_json")?,
                operation_id: row.try_get("operation_id")?,
                before_revision: row.try_get("before_revision")?,
                after_revision: row.try_get("after_revision")?,
                action: row.try_get("action")?,
                change_summary_json: row.try_get("change_summary_json")?,
                reason: row.try_get("reason")?,
                ts_ms: row.try_get("ts_ms")?,
            })
        }
        /// Atomically enroll a newly inserted session into running experiments
        /// inside the caller's session-creation transaction before publication.
        pub(in crate::store) async fn $enroll_fn(
            tx: &mut sqlx::Transaction<'_, $db>,
            meta: &SessionMeta,
            enrollment: Option<&SessionEnrollmentInput>,
        ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
            let Some(question) = Question::of(meta, enrollment) else {
                return Ok(Vec::new());
            };

            // Read the authoritative session incarnation timestamp committed in this tx.
            let created_sql = concat!(
                "SELECT ", $sess_created_expr, " AS session_created_at_ms FROM sessions WHERE id = $1"
            );
            let session_created_at_ms: i64 = sql::query_scalar(created_sql)
                .bind(&meta.id)
                .fetch_one(&mut **tx)
                .await
                .with_context(|| format!("read session incarnation timestamp for {}", meta.id))?;
            let session = NewSession {
                meta,
                enrollment,
                created_at_ms: session_created_at_ms,
                assigned_at_ms: now_ms(),
            };
            let assignments = match question {
                Question::Pinned { owner, pin } => {
                    let row: Option<$row_ty> = sql::query(
                        "SELECT id, owner_user_id, name, description, layer, state, revision, \
                         spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                         halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                         FROM experiments WHERE id = $1 AND owner_user_id = $2",
                    )
                    .bind(&pin.experiment_id)
                    .bind(owner)
                    .fetch_optional(&mut **tx)
                    .await?;
                    let experiment = row.map(|row| $dec_exp(&row)).transpose()?;
                    vec![session.pinned(pin, experiment.as_ref())?]
                }
                Question::Running { owner } => {
                    let rows: Vec<$row_ty> = sql::query(
                        "SELECT id, owner_user_id, name, description, layer, state, revision, \
                         spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                         halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                         FROM experiments \
                         WHERE owner_user_id = $1 AND state = 'running' AND safety_fenced = 0 \
                         ORDER BY layer ASC, id ASC",
                    )
                    .bind(owner)
                    .fetch_all(&mut **tx)
                    .await?;
                    let running = rows.iter().map($dec_exp).collect::<Result<Vec<_>>>()?;
                    session.running(&running)?
                }
            };
            for assignment in &assignments {
                $insert_assign_fn(tx, assignment).await?;
            }
            Ok(assignments)
        }

        impl $storage {
            pub(super) async fn create_experiment(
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
                spec.validate(floors)?;
                let (spec_json, spec_sha256) = spec.canonical_json_and_sha256()?;
                let ts = now_ms();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "experiments::create_experiment").await?;
                sql::query(
                    "INSERT INTO experiments \
                     (id, owner_user_id, name, description, layer, state, revision, spec_sha256, \
                      spec_json, safety_fenced, fenced_capability_json, winner_arm, halt_reason, \
                      created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, 'draft', 1, $6, $7, 0, NULL, NULL, NULL, $8, NULL, $8, NULL)",
                )
                .bind(&spec.id)
                .bind(owner_user_id)
                .bind(&spec.name)
                .bind(&spec.description)
                .bind(spec.layer.as_str())
                .bind(&spec_sha256)
                .bind(&spec_json)
                .bind(ts)
                .execute(&mut *tx)
                .await
                .with_context(|| format!("INSERT experiment {}", spec.id))?;

                sql::query(
                    "INSERT INTO experiment_revisions (experiment_id, revision, spec_sha256, spec_json, created_at_ms) \
                     VALUES ($1, 1, $2, $3, $4)",
                )
                .bind(&spec.id)
                .bind(&spec_sha256)
                .bind(&spec_json)
                .bind(ts)
                .execute(&mut *tx)
                .await?;

                $insert_audit_fn(
                    &mut tx,
                    &spec.id,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    None,
                    1,
                    "create_draft",
                    &json!({"layer": spec.layer.as_str(), "spec_sha256": spec_sha256}).to_string(),
                    reason,
                    ts,
                )
                .await?;

                let row: $row_ty = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1",
                )
                .bind(&spec.id)
                .fetch_one(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                $dec_exp(&row)
            }

            pub(super) async fn update_experiment_draft(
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
                spec.validate(floors)?;
                let (spec_json, spec_sha256) = spec.canonical_json_and_sha256()?;
                let ts = now_ms();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "experiments::update_experiment_draft").await?;
                let existing_row: Option<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
                )
                .bind(&spec.id)
                .bind(owner_user_id)
                .fetch_optional(&mut *tx)
                .await?;
                let existing = existing_row
                    .map(|r| $dec_exp(&r))
                    .transpose()?
                    .ok_or_else(|| anyhow::anyhow!("not_found"))?;
                ensure!(
                    existing.state == ExperimentState::Draft,
                    "experiment_not_draft"
                );
                ensure!(existing.revision == expected_revision, "revision_conflict");
                let next_rev = existing.revision + 1;
                let updated = sql::query(
                    "UPDATE experiments \
                     SET name = $1, description = $2, layer = $3, revision = $4, \
                         spec_sha256 = $5, spec_json = $6, updated_at_ms = $7 \
                     WHERE id = $8 AND owner_user_id = $9 AND state = 'draft' AND revision = $10",
                )
                .bind(&spec.name)
                .bind(&spec.description)
                .bind(spec.layer.as_str())
                .bind(next_rev)
                .bind(&spec_sha256)
                .bind(&spec_json)
                .bind(ts)
                .bind(&spec.id)
                .bind(owner_user_id)
                .bind(expected_revision)
                .execute(&mut *tx)
                .await?;
                ensure!(updated.rows_affected() == 1, "revision_conflict");

                sql::query(
                    "INSERT INTO experiment_revisions (experiment_id, revision, spec_sha256, spec_json, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5)",
                )
                .bind(&spec.id)
                .bind(next_rev)
                .bind(&spec_sha256)
                .bind(&spec_json)
                .bind(ts)
                .execute(&mut *tx)
                .await?;

                $insert_audit_fn(
                    &mut tx,
                    &spec.id,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    Some(expected_revision),
                    next_rev,
                    "update_draft",
                    &json!({"before_sha256": existing.spec_sha256, "after_sha256": spec_sha256})
                        .to_string(),
                    reason,
                    ts,
                )
                .await?;

                let row: $row_ty = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1",
                )
                .bind(&spec.id)
                .fetch_one(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                $dec_exp(&row)
            }

            pub(super) async fn get_experiment(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
            ) -> Result<Option<ExperimentRecord>> {
                let row: Option<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
                )
                .bind(experiment_id)
                .bind(owner_user_id)
                .fetch_optional(&self.pool)
                .await?;
                row.map(|r| $dec_exp(&r)).transpose()
            }

            pub(super) async fn get_experiment_revision(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
                revision: i64,
            ) -> Result<Option<ExperimentRevisionRecord>> {
                let row: Option<$row_ty> = sql::query(
                    "SELECT r.experiment_id, r.revision, r.spec_sha256, r.spec_json, r.created_at_ms \
                     FROM experiment_revisions r \
                     JOIN experiments e ON e.id = r.experiment_id \
                     WHERE r.experiment_id = $1 AND r.revision = $2 AND e.owner_user_id = $3",
                )
                .bind(experiment_id)
                .bind(revision)
                .bind(owner_user_id)
                .fetch_optional(&self.pool)
                .await?;
                row.map(|r| $dec_rev(&r)).transpose()
            }

            pub(super) async fn list_experiments(
                &self,
                owner_user_id: &str,
                state_filter: Option<ExperimentState>,
                layer_filter: Option<ExperimentLayer>,
                limit: usize,
                offset: usize,
            ) -> Result<Vec<ExperimentRecord>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments \
                     WHERE owner_user_id = $1 \
                       AND ($2 IS NULL OR state = $2) \
                       AND ($3 IS NULL OR layer = $3) \
                     ORDER BY updated_at_ms DESC, id ASC \
                     LIMIT $4 OFFSET $5",
                )
                .bind(owner_user_id)
                .bind(state_filter.map(ExperimentState::as_str))
                .bind(layer_filter.map(ExperimentLayer::as_str))
                .bind(i64::try_from(limit.clamp(1, 200)).unwrap_or(50))
                .bind(i64::try_from(offset).unwrap_or(0))
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_exp).collect()
            }

            pub(super) async fn list_running_experiments_all_owners(
                &self,
            ) -> Result<Vec<ExperimentRecord>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments \
                     WHERE state = 'running' \
                     ORDER BY updated_at_ms DESC, id ASC",
                )
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_exp).collect()
            }

            pub(super) async fn list_experiment_audit_log(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
                limit: usize,
            ) -> Result<Vec<ExperimentAuditRecord>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT a.id, a.experiment_id, a.actor_kind, a.actor_session_id, \
                     a.origin_principal_json, a.operation_id, a.before_revision, a.after_revision, \
                     a.action, a.change_summary_json, a.reason, a.ts_ms \
                     FROM experiment_audit_log a \
                     JOIN experiments e ON e.id = a.experiment_id \
                     WHERE a.experiment_id = $1 AND e.owner_user_id = $2 \
                     ORDER BY a.ts_ms DESC, a.id DESC \
                     LIMIT $3",
                )
                .bind(experiment_id)
                .bind(owner_user_id)
                .bind(i64::try_from(limit.clamp(1, 200)).unwrap_or(50))
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_audit).collect()
            }

            pub(super) async fn pause_experiment(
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
                let ts = now_ms();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "experiments::pause_experiment").await?;
                let row: Option<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
                )
                .bind(experiment_id)
                .bind(owner_user_id)
                .fetch_optional(&mut *tx)
                .await?;
                let exp = row
                    .map(|r| $dec_exp(&r))
                    .transpose()?
                    .ok_or_else(|| anyhow::anyhow!("not_found"))?;
                if let Some(rev) = expected_revision {
                    ensure!(exp.revision == rev, "revision_conflict");
                }
                ensure!(
                    exp.state == ExperimentState::Running,
                    "experiment_not_running"
                );
                let next_rev = exp.revision + 1;
                sql::query(
                    "UPDATE experiments \
                     SET state = 'paused', halt_reason = $1, revision = $2, updated_at_ms = $3 \
                     WHERE id = $4 AND revision = $5",
                )
                .bind(reason)
                .bind(next_rev)
                .bind(ts)
                .bind(experiment_id)
                .bind(exp.revision)
                .execute(&mut *tx)
                .await?;

                $insert_audit_fn(
                    &mut tx,
                    experiment_id,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    operation_id,
                    Some(exp.revision),
                    next_rev,
                    "pause",
                    &json!({"reason": reason}).to_string(),
                    reason,
                    ts,
                )
                .await?;

                let out: $row_ty = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1",
                )
                .bind(experiment_id)
                .fetch_one(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                $dec_exp(&out)
            }

            /// Instantaneous active safety fence (`halted_safety` + `safety_fenced = 1`).
            /// Overrides sample floors, SRM, and ordinary pause; marks all assignments
            /// for this experiment `fenced` so running & reawakened sessions fail closed.
            pub(super) async fn halt_experiment_safety(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
                fenced_capability: &Value,
                actor_kind: ExperimentActorKind,
                actor_session_id: Option<&str>,
                origin_principal_json: &str,
                reason: &str,
            ) -> Result<ExperimentRecord> {
                let ts = now_ms();
                let fenced_json = fenced_capability.to_string();
                let mut tx = sql::labeled_begin(&self.pool, $begin, "experiments::halt_experiment_safety").await?;
                let row: Option<$row_ty> = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1 AND owner_user_id = $2",
                )
                .bind(experiment_id)
                .bind(owner_user_id)
                .fetch_optional(&mut *tx)
                .await?;
                let exp = row
                    .map(|r| $dec_exp(&r))
                    .transpose()?
                    .ok_or_else(|| anyhow::anyhow!("not_found"))?;
                let next_rev = exp.revision + 1;
                sql::query(
                    "UPDATE experiments \
                     SET state = 'halted_safety', safety_fenced = 1, \
                         fenced_capability_json = $1, halt_reason = $2, \
                         revision = $3, updated_at_ms = $4 \
                     WHERE id = $5",
                )
                .bind(&fenced_json)
                .bind(reason)
                .bind(next_rev)
                .bind(ts)
                .bind(experiment_id)
                .execute(&mut *tx)
                .await?;

                sql::query(
                    "UPDATE session_experiment_assignments \
                     SET exposure_state = 'fenced' \
                     WHERE experiment_id = $1 AND arm_id IS NOT NULL",
                )
                .bind(experiment_id)
                .execute(&mut *tx)
                .await?;

                $insert_audit_fn(
                    &mut tx,
                    experiment_id,
                    actor_kind,
                    actor_session_id,
                    origin_principal_json,
                    None,
                    Some(exp.revision),
                    next_rev,
                    "halt_safety_fence",
                    &json!({"fenced_capability": fenced_capability, "reason": reason}).to_string(),
                    reason,
                    ts,
                )
                .await?;

                let out: $row_ty = sql::query(
                    "SELECT id, owner_user_id, name, description, layer, state, revision, \
                     spec_sha256, spec_json, safety_fenced, fenced_capability_json, winner_arm, \
                     halt_reason, created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms \
                     FROM experiments WHERE id = $1",
                )
                .bind(experiment_id)
                .fetch_one(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                $dec_exp(&out)
            }

            pub(super) async fn list_session_experiment_assignments(
                &self,
                session_id: &str,
            ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT session_id, session_created_at_ms, agent_no, experiment_id, experiment_revision, \
                     layer, arm_id, assignment_prob_bps, assignment_source, exposure_state, \
                     ineligible_reason, resolved_target_json, assigned_at_ms \
                     FROM session_experiment_assignments \
                     WHERE session_id = $1 \
                     ORDER BY assigned_at_ms ASC, layer ASC",
                )
                .bind(session_id)
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_assign).collect()
            }

            pub(super) async fn list_experiment_assignments(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
                arm_filter: Option<&str>,
                source_filter: Option<AssignmentSource>,
                limit: usize,
                offset: usize,
            ) -> Result<Vec<SessionExperimentAssignmentRecord>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT a.session_id, a.session_created_at_ms, a.agent_no, a.experiment_id, \
                     a.experiment_revision, a.layer, a.arm_id, a.assignment_prob_bps, \
                     a.assignment_source, a.exposure_state, a.ineligible_reason, \
                     a.resolved_target_json, a.assigned_at_ms \
                     FROM session_experiment_assignments a \
                     JOIN experiments e ON e.id = a.experiment_id \
                     WHERE a.experiment_id = $1 AND e.owner_user_id = $2 \
                       AND ($3 IS NULL OR a.arm_id = $3) \
                       AND ($4 IS NULL OR a.assignment_source = $4) \
                     ORDER BY a.assigned_at_ms DESC, a.session_id ASC \
                     LIMIT $5 OFFSET $6",
                )
                .bind(experiment_id)
                .bind(owner_user_id)
                .bind(arm_filter)
                .bind(source_filter.map(AssignmentSource::as_str))
                .bind(i64::try_from(limit.clamp(1, 200)).unwrap_or(50))
                .bind(i64::try_from(offset).unwrap_or(0))
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_assign).collect()
            }

            pub(super) async fn update_assignment_exposure(
                &self,
                session_id: &str,
                session_created_at_ms: i64,
                experiment_id: &str,
                next_state: ExposureState,
            ) -> Result<bool> {
                let res = sql::query(
                    "UPDATE session_experiment_assignments \
                     SET exposure_state = $1 \
                     WHERE session_id = $2 AND session_created_at_ms = $3 AND experiment_id = $4 \
                       AND exposure_state = 'assigned_pending'",
                )
                .bind(next_state.as_str())
                .bind(session_id)
                .bind(session_created_at_ms)
                .bind(experiment_id)
                .execute(&self.pool)
                .await?;
                Ok(res.rows_affected() == 1)
            }

            /// Return any active safety-fenced experiments assigned to `session_id`
            /// for a given capability layer (fast fail-closed dispatch check).
            pub(super) async fn active_safety_fences_for_session(
                &self,
                session_id: &str,
                layer: ExperimentLayer,
            ) -> Result<Vec<(String, Option<String>)>> {
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT e.id, e.fenced_capability_json \
                     FROM session_experiment_assignments a \
                     JOIN experiments e ON e.id = a.experiment_id \
                     WHERE a.session_id = $1 AND a.layer = $2 AND a.arm_id IS NOT NULL \
                       AND (e.safety_fenced = 1 OR e.state = 'halted_safety' OR a.exposure_state = 'fenced')",
                )
                .bind(session_id)
                .bind(layer.as_str())
                .fetch_all(&self.pool)
                .await?;
                let mut out = Vec::with_capacity(rows.len());
                for r in rows {
                    let id: String = r.try_get("id")?;
                    let cap: Option<String> = r.try_get("fenced_capability_json")?;
                    out.push((id, cap));
                }
                Ok(out)
            }

            /// Transitive anti-self-promotion check: returns true if ANY session in
            /// `lineage_session_ids` is assigned to any experiment in `layer` (or
            /// specifically `experiment_id`).
            pub(super) async fn any_session_enrolled_in_layer(
                &self,
                lineage_session_ids: &[String],
                layer: ExperimentLayer,
            ) -> Result<bool> {
                for sid in lineage_session_ids {
                    let count: i64 = sql::query_scalar(
                        "SELECT COUNT(*) FROM session_experiment_assignments \
                         WHERE session_id = $1 AND layer = $2 AND arm_id IS NOT NULL",
                    )
                    .bind(sid)
                    .bind(layer.as_str())
                    .fetch_one(&self.pool)
                    .await?;
                    if count > 0 {
                        return Ok(true);
                    }
                }
                Ok(false)
            }

            /// Ingest a bounded batch of closed-vocabulary MCP call facts with
            /// idempotent `(session_id, session_created_at_ms, producer_kind, event_id)` deduplication.
            pub(super) async fn insert_experiment_mcp_call_facts_batch(
                &self,
                place: &sqlx::Pool<$db>,
                facts: &[ExperimentMcpCallFact],
            ) -> Result<FactBatchIngestResult> {
                if facts.is_empty() {
                    return Ok(FactBatchIngestResult::default());
                }
                let mut tx = sql::labeled_begin(place, $begin, "experiments::insert_experiment_mcp_call_facts_batch").await?;
                let mut out = FactBatchIngestResult::default();
                for raw in facts {
                    let fact = raw.clone().sanitized();
                    let res = sql::query(
                        "INSERT INTO experiment_mcp_call_facts \
                         (session_id, session_created_at_ms, producer_kind, event_id, subagent_id, \
                          occurred_at_ms, ingested_at_ms, provider, model_bucket, server, tool_name, \
                          mode, inner_op, inner_call_bucket, help_topic, is_repeat_help, is_paginated, \
                          discovery_source, status, error_code, truncated, response_bytes, duration_ms, \
                          safety_flag, agent_no) \
                         VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                                 $16, $17, $18, $19, $20, $21, $22, $23, $24, $25) \
                         ON CONFLICT (session_id, session_created_at_ms, producer_kind, event_id) DO NOTHING",
                    )
                    .bind(&fact.session_id)
                    .bind(fact.session_created_at_ms)
                    .bind(fact.producer_kind.as_str())
                    .bind(&fact.event_id)
                    .bind(fact.subagent_id.as_deref())
                    .bind(fact.occurred_at_ms)
                    .bind(fact.ingested_at_ms)
                    .bind(&fact.provider)
                    .bind(&fact.model_bucket)
                    .bind(fact.server.as_str())
                    .bind(&fact.tool_name)
                    .bind(fact.mode.as_str())
                    .bind(&fact.inner_op)
                    .bind(&fact.inner_call_bucket)
                    .bind(fact.help_topic.as_deref())
                    .bind(i32::from(fact.is_repeat_help))
                    .bind(i32::from(fact.is_paginated))
                    .bind(fact.discovery_source.map(|d| d.as_str()))
                    .bind(fact.status.as_str())
                    .bind(fact.error_code.as_deref())
                    .bind(i32::from(fact.truncated))
                    .bind(fact.response_bytes)
                    .bind(fact.duration_ms)
                    .bind(fact.safety_flag.map(|f| f.as_str()))
                    .bind(fact.agent_no)
                    .execute(&mut *tx)
                    .await?;
                    if res.rows_affected() == 1 {
                        out.inserted += 1;
                    } else {
                        out.duplicates_ignored += 1;
                    }
                }
                sql::commit(tx).await?;
                Ok(out)
            }

            pub(super) async fn prune_experiment_mcp_call_facts(
                &self,
                place: &sqlx::Pool<$db>,
                retention_days: i64,
            ) -> Result<u64> {
                let cutoff = now_ms() - retention_days.max(1) * 86_400_000;
                let res = sql::query(
                    "DELETE FROM experiment_mcp_call_facts WHERE occurred_at_ms < $1",
                )
                .bind(cutoff)
                .execute(place)
                .await?;
                Ok(res.rows_affected())
            }

            pub(super) async fn insert_experiment_decision_snapshot(
                &self,
                snap: &ExperimentDecisionSnapshotRecord,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO experiment_decision_snapshots \
                     (snapshot_id, experiment_id, owner_user_hash, experiment_revision, \
                      analysis_version, cutoff_ms, cohort_counts_json, missingness_json, \
                      srm_json, stats_json, verdict, reasons_json, created_at_ms) \
                     VALUES ($1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13)",
                )
                .bind(&snap.snapshot_id)
                .bind(&snap.experiment_id)
                .bind(&snap.owner_user_hash)
                .bind(snap.experiment_revision)
                .bind(&snap.analysis_version)
                .bind(snap.cutoff_ms)
                .bind(&snap.cohort_counts_json)
                .bind(&snap.missingness_json)
                .bind(&snap.srm_json)
                .bind(&snap.stats_json)
                .bind(&snap.verdict)
                .bind(&snap.reasons_json)
                .bind(snap.created_at_ms)
                .execute(&self.pool)
                .await?;
                Ok(())
            }

            pub(super) async fn list_experiment_decision_snapshots(
                &self,
                owner_user_id: &str,
                experiment_id: &str,
            ) -> Result<Vec<ExperimentDecisionSnapshotRecord>> {
                let owner_hash = salted_owner_hash(owner_user_id, experiment_id);
                let rows: Vec<$row_ty> = sql::query(
                    "SELECT snapshot_id, experiment_id, owner_user_hash, experiment_revision, \
                     analysis_version, cutoff_ms, cohort_counts_json, missingness_json, \
                     srm_json, stats_json, verdict, reasons_json, created_at_ms \
                     FROM experiment_decision_snapshots \
                     WHERE experiment_id = $1 AND owner_user_hash = $2 \
                     ORDER BY created_at_ms DESC",
                )
                .bind(experiment_id)
                .bind(&owner_hash)
                .fetch_all(&self.pool)
                .await?;
                rows.iter().map($dec_snap).collect()
            }

            /// Compute full stratified live metrics, pre-aggregated strictly at
            /// `(session_id, session_created_at_ms)` grain (zero fact multiplication),
            /// with cohort-stratified SRM, 2,000-resample cluster bootstrap CIs,
            /// separate observable success proxies, rolling operational guardrail
            /// status, and `decision_rule_insitu_v1` verdict.
            async fn fetch_call_aggs(
                &self,
                place: &sqlx::Pool<$db>,
                assigned: &Assigned,
                cutoff_ms: i64,
                window_start_ms: i64,
            ) -> Result<CallAggState> {
                let mut state = CallAggState::default();
                let mut streak_state: BTreeMap<(String, i64, i32), (String, u32)> = BTreeMap::new();
                for sessions in assigned.pages() {
                    let query = format!(
                        "SELECT f.session_id, f.session_created_at_ms, f.agent_no, f.subagent_id, \
                         f.occurred_at_ms, f.provider, f.model_bucket, f.server, f.tool_name, \
                         f.mode, f.inner_op, f.is_repeat_help, f.is_paginated, f.status, \
                         f.truncated, f.duration_ms, f.safety_flag \
                         FROM experiment_mcp_call_facts f \
                         WHERE f.occurred_at_ms <= $1 AND f.session_id IN ({}) \
                         ORDER BY f.session_id, f.session_created_at_ms, f.occurred_at_ms ASC",
                        placeholders(2, sessions.len())
                    );
                    let mut query = sql::query(&query).bind(cutoff_ms);
                    for session in sessions {
                        query = query.bind(session);
                    }
                    let fact_rows: Vec<$row_ty> = query.fetch_all(place).await?;
                for r in &fact_rows {
                    let row = RawFactRow {
                        session_id: r.try_get("session_id")?,
                        session_created_at_ms: r.try_get("session_created_at_ms")?,
                        agent_no: r.try_get("agent_no")?,
                        subagent_id: r.try_get("subagent_id")?,
                        occurred_at_ms: r.try_get("occurred_at_ms")?,
                        provider: r.try_get("provider")?,
                        model_bucket: r.try_get("model_bucket")?,
                        server: r.try_get("server")?,
                        tool_name: r.try_get("tool_name")?,
                        call_mode: r.try_get("mode")?,
                        inner_op: r.try_get("inner_op")?,
                        is_repeat_help: r.try_get::<i32, _>("is_repeat_help")? != 0,
                        is_paginated: r.try_get::<i32, _>("is_paginated")? != 0,
                        status: r.try_get("status")?,
                        truncated: r.try_get::<i32, _>("truncated")? != 0,
                        duration_ms: r.try_get("duration_ms")?,
                        safety_flag: r.try_get("safety_flag")?,
                    };
                    if assigned.has_call(&row) {
                        fold_call_fact_row(row, window_start_ms, &mut state, &mut streak_state);
                    }
                }
                }
                Ok(state)
            }

            async fn fetch_turn_aggs(
                &self,
                place: &sqlx::Pool<$db>,
                assigned: &Assigned,
                cutoff_ms: i64,
            ) -> Result<BTreeMap<(String, i64, i32), SessionTurnAgg>> {
                let mut turn_aggs: BTreeMap<(String, i64, i32), SessionTurnAgg> = BTreeMap::new();
                for sessions in assigned.pages() {
                    let query = format!(
                        "SELECT t.session_id, t.session_created_at_ms, COALESCE(t.agent_no,1) AS agent_no, \
                         t.provider, t.model, t.stop_reason, t.prompt_origin, t.usage_observed, t.total_tokens \
                         FROM turn_cache_facts t \
                         WHERE t.occurred_at_ms <= $1 AND t.session_id IN ({})",
                        placeholders(2, sessions.len())
                    );
                    let mut query = sql::query(&query).bind(cutoff_ms);
                    for session in sessions {
                        query = query.bind(session);
                    }
                    let turn_rows: Vec<$row_ty> = query.fetch_all(place).await?;
                for r in &turn_rows {
                    let sid: String = r.try_get("session_id")?;
                    let sc: i64 = r.try_get("session_created_at_ms")?;
                    let prov: String = r.try_get("provider")?;
                    let model: Option<String> = r.try_get("model")?;
                    let stop_reason: String = r.try_get("stop_reason")?;
                    let prompt_origin: String = r.try_get("prompt_origin")?;
                    let usage_observed: i32 = r.try_get("usage_observed")?;
                    let total_tokens: Option<i64> = r.try_get("total_tokens")?;

                    let agent: i32 = r.try_get("agent_no")?;
                    if !assigned.has(&sid, sc, agent) {
                        continue;
                    }
                    let agg = turn_aggs.entry((sid, sc, agent)).or_default();
                    if prompt_origin == "human" || prompt_origin.is_empty() {
                        agg.human_turns += 1;
                        if stop_reason == "EndTurn" || stop_reason == "end_turn" {
                            agg.clean_end_turns += 1;
                        }
                    }
                    if usage_observed != 0
                        && let Some(toks) = total_tokens
                        && toks > 0
                    {
                        agg.usage_observed_turns += 1;
                        agg.total_tokens = agg
                            .total_tokens
                            .saturating_add(u64::try_from(toks).unwrap_or(0));
                    }
                    if agg.observed_provider.is_none() {
                        agg.observed_provider = Some(prov);
                    }
                    if agg.observed_model.is_none()
                        && let Some(m) = model.filter(|m| !m.is_empty())
                    {
                        agg.observed_model = Some(m);
                    }
                }
                }
                Ok(turn_aggs)
            }

            pub(super) async fn compute_experiment_metrics_report(
                &self,
                place: &sqlx::Pool<$db>,
                definition: Definition,
                mode: &str,
                provider_filter: Option<&str>,
                floors: ExperimentPolicyFloors,
                facts_loss_detected: bool,
                cutoff_ms: i64,
            ) -> Result<ExperimentMetricsReport> {
                let exp = definition.record.clone();
                let experiment_id = exp.id.as_str();
                let spec = exp.parsed_spec()?;

                let assign_rows: Vec<$row_ty> = sql::query(
                    "SELECT a.session_id, a.session_created_at_ms, a.agent_no, a.experiment_id, \
                     a.experiment_revision, a.layer, a.arm_id, a.assignment_prob_bps, \
                     a.assignment_source, a.exposure_state, a.ineligible_reason, \
                     a.resolved_target_json, a.assigned_at_ms, sa.provider AS session_provider \
                     FROM session_experiment_assignments a \
                     JOIN session_agents sa ON sa.session_id=a.session_id AND sa.agent_no=a.agent_no \
                     WHERE a.experiment_id = $1 AND a.assigned_at_ms <= $2",
                )
                .bind(experiment_id)
                .bind(cutoff_ms)
                .fetch_all(&self.pool)
                .await?;

                let mut assignments = Vec::with_capacity(assign_rows.len());
                let mut session_provider_map: BTreeMap<(String, i64, i32), String> = BTreeMap::new();
                for r in &assign_rows {
                    let mut rec = $dec_assign(r)?;
                    definition.fence(&mut rec);
                    let prov: String = r.try_get("session_provider")?;
                    session_provider_map.insert(
                        (rec.session_id.clone(), rec.session_created_at_ms, rec.agent_no),
                        prov,
                    );
                    assignments.push(rec);
                }

                // The facts can be in another database, so nothing joins them.
                let assigned: Vec<(String, i64, i32, String)> = sql::query_as(
                    "SELECT session_id, session_created_at_ms, agent_no, layer \
                     FROM session_experiment_assignments WHERE experiment_id = $1",
                )
                .bind(experiment_id)
                .fetch_all(&self.pool)
                .await?;
                let assigned = Assigned::new(assigned);

                let window_start_ms =
                    cutoff_ms - i64::from(spec.guardrails.rolling_window_minutes) * 60_000;
                let call_state = self
                    .fetch_call_aggs(place, &assigned, cutoff_ms, window_start_ms)
                    .await?;
                let turn_aggs = self.fetch_turn_aggs(place, &assigned, cutoff_ms).await?;

                assemble_experiment_metrics_report(
                    RawMetricsInputs {
                        exp,
                        spec,
                        assignments,
                        session_provider_map,
                        call_aggs: call_state.call_aggs,
                        turn_aggs,
                        window_calls_by_session: call_state.window_calls_by_session,
                        subagent_calls: call_state.subagent_calls,
                        subagent_errors: call_state.subagent_errors,
                        confirmed_safety_breaches: call_state.confirmed_safety_breaches,
                    },
                    mode,
                    provider_filter,
                    floors,
                    facts_loss_detected,
                    cutoff_ms,
                )
            }
        }
    };
}

impl_experiments_backend!(
    PostgresStorage,
    sqlx::Postgres,
    sqlx::postgres::PgRow,
    enroll_session_in_tx_pg,
    insert_assignment_row_tx_pg,
    insert_audit_tx_pg,
    decode_experiment_row_pg,
    decode_revision_row_pg,
    decode_proposal_row_pg,
    decode_assignment_row_pg,
    decode_snapshot_row_pg,
    decode_audit_row_pg,
    "round(extract(epoch FROM created_at) * 1000)::bigint",
    "owner_user_id IS NOT DISTINCT FROM $1",
    "BEGIN"
);

impl_experiments_backend!(
    SqliteStorage,
    sqlx::Sqlite,
    sqlx::sqlite::SqliteRow,
    enroll_session_in_tx_sqlite,
    insert_assignment_row_tx_sqlite,
    insert_audit_tx_sqlite,
    decode_experiment_row_sqlite,
    decode_revision_row_sqlite,
    decode_proposal_row_sqlite,
    decode_assignment_row_sqlite,
    decode_snapshot_row_sqlite,
    decode_audit_row_sqlite,
    "created_at_ms",
    "owner_user_id IS $1",
    "BEGIN IMMEDIATE"
);

#[cfg(test)]
async fn one_assignment_per_experiment_contract(url: &str) {
    use crate::store::StorageBackend;
    let dir = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect(url, dir.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    super::tests::create_owner(&store, "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "owner").await;
    let spec = super::tests::sample_cowboy_spec("fixture-exp");
    let exp = super::tests::start_experiment_for_test(
        &store,
        "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        &spec,
        "agent-fixture",
    )
    .await;
    let meta =
        super::tests::sample_session("switched", "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa", "codex");
    store.insert_session(&meta).await.unwrap();
    let created:i64=match &store.backend {
        StorageBackend::Postgres(db)=>sql::query_scalar("SELECT round(extract(epoch FROM created_at)*1000)::bigint FROM sessions WHERE id='switched'").fetch_one(&db.pool).await.unwrap(),
        StorageBackend::Sqlite(db)=>sql::query_scalar("SELECT created_at_ms FROM sessions WHERE id='switched'").fetch_one(&db.pool).await.unwrap(),
    };
    let record = SessionExperimentAssignmentRecord {
        session_id: meta.id.clone(),
        agent_no: 1,
        session_created_at_ms: created,
        experiment_id: exp,
        experiment_revision: 1,
        layer: ExperimentLayer::CowboyMcp,
        arm_id: None,
        assignment_prob_bps: None,
        assignment_source: AssignmentSource::Ineligible,
        exposure_state: ExposureState::AssignedUnexposed,
        ineligible_reason: None,
        resolved_target_json: "{}".into(),
        assigned_at_ms: 0,
    };
    match &store.backend {
        StorageBackend::Postgres(db) => {
            let mut tx = sql::begin(&db.pool).await.unwrap();
            insert_assignment_row_tx_pg(&mut tx, &record).await.unwrap();
            sql::commit(tx).await.unwrap();
        }
        StorageBackend::Sqlite(db) => {
            let mut tx = sql::begin(&db.pool).await.unwrap();
            insert_assignment_row_tx_sqlite(&mut tx, &record)
                .await
                .unwrap();
            sql::commit(tx).await.unwrap();
        }
    }
    crate::store::fixtures::advance_agent(&store, "switched", 2, "claude-code", "default", None)
        .await;
    match &store.backend {
        StorageBackend::Postgres(db) => {
            let mut tx = sql::begin(&db.pool).await.unwrap();
            insert_assignment_row_tx_pg(&mut tx, &record).await.unwrap();
            sql::commit(tx).await.unwrap();
        }
        StorageBackend::Sqlite(db) => {
            let mut tx = sql::begin(&db.pool).await.unwrap();
            insert_assignment_row_tx_sqlite(&mut tx, &record)
                .await
                .unwrap();
            sql::commit(tx).await.unwrap();
        }
    }
    let query = "SELECT a.agent_no,sa.provider FROM session_experiment_assignments a JOIN session_agents sa ON sa.session_id=a.session_id AND sa.agent_no=a.agent_no WHERE a.session_id='switched'";
    let assigned: Vec<(i32, String)> = match &store.backend {
        StorageBackend::Postgres(db) => sql::query_as(query).fetch_all(&db.pool).await.unwrap(),
        StorageBackend::Sqlite(db) => sql::query_as(query).fetch_all(&db.pool).await.unwrap(),
    };
    assert_eq!(assigned, vec![(1, "codex".into())]);
}

#[cfg(test)]
#[tokio::test]
async fn one_assignment_per_experiment_until_s2_and_metrics_join_the_agent() {
    one_assignment_per_experiment_contract("sqlite::memory:").await;
}
