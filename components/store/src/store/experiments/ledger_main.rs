//! What the move needs from the main Store: all definitions, the copy that the
//! creation of a session reads, and the way back.
use anyhow::Result;

use super::{
    ledger::{Definition, Definitions},
    queries::{
        decode_audit_row_pg, decode_audit_row_sqlite, decode_experiment_row_pg,
        decode_experiment_row_sqlite, decode_proposal_row_pg, decode_proposal_row_sqlite,
        decode_revision_row_pg, decode_revision_row_sqlite, decode_snapshot_row_pg,
        decode_snapshot_row_sqlite,
    },
    types::{ExperimentRecord, ExperimentState},
};
use crate::store::{PostgresStorage, SqliteStorage, observed_sql as sql};

/// At most one experiment of a layer runs, also between two rows. So whatever
/// stops is written first.
fn stopped_first(rows: &[Definition]) -> Vec<&ExperimentRecord> {
    let mut rows: Vec<_> = rows.iter().map(|row| &row.record).collect();
    rows.sort_by_key(|row| row.state == ExperimentState::Running);
    rows
}

macro_rules! impl_definitions_backend {
    (
        $storage:ty, $db:ty, $copy:ident, $experiment:ident, $revision:ident, $proposal:ident,
        $audit:ident, $snapshot:ident, $last_audit:literal,
        $forget_last_audit:expr, $set_last_audit:literal
    ) => {
        /// A row that is already newer stays: two copies can overtake each other.
        async fn $copy(tx: &mut sqlx::Transaction<'_, $db>, rows: &[Definition]) -> Result<()> {
            for row in stopped_first(rows) {
                sql::query(
                    "INSERT INTO experiments \
                     (id, owner_user_id, name, description, layer, state, revision, spec_sha256, \
                      spec_json, safety_fenced, fenced_capability_json, winner_arm, halt_reason, \
                      created_at_ms, started_at_ms, updated_at_ms, concluded_at_ms) \
                     VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16,$17) \
                     ON CONFLICT (id) DO UPDATE SET name=excluded.name, \
                      description=excluded.description, layer=excluded.layer, \
                      state=excluded.state, revision=excluded.revision, \
                      spec_sha256=excluded.spec_sha256, spec_json=excluded.spec_json, \
                      safety_fenced=excluded.safety_fenced, \
                      fenced_capability_json=excluded.fenced_capability_json, \
                      winner_arm=excluded.winner_arm, halt_reason=excluded.halt_reason, \
                      started_at_ms=excluded.started_at_ms, \
                      updated_at_ms=excluded.updated_at_ms, \
                      concluded_at_ms=excluded.concluded_at_ms \
                     WHERE experiments.revision < excluded.revision",
                )
                .bind(&row.id)
                .bind(&row.owner_user_id)
                .bind(&row.name)
                .bind(&row.description)
                .bind(row.layer.as_str())
                .bind(row.state.as_str())
                .bind(row.revision)
                .bind(&row.spec_sha256)
                .bind(&row.spec_json)
                .bind(i32::from(row.safety_fenced))
                .bind(row.fenced_capability_json.as_deref())
                .bind(row.winner_arm.as_deref())
                .bind(row.halt_reason.as_deref())
                .bind(row.created_at_ms)
                .bind(row.started_at_ms)
                .bind(row.updated_at_ms)
                .bind(row.concluded_at_ms)
                .execute(&mut **tx)
                .await?;
            }
            Ok(())
        }

        impl $storage {
            pub(super) async fn all_definitions(&self) -> Result<Definitions> {
                macro_rules! all {
                    ($table:literal, $decode:ident) => {
                        sql::query(concat!("SELECT * FROM ", $table))
                            .fetch_all(&self.pool)
                            .await?
                            .iter()
                            .map($decode)
                            .collect::<Result<Vec<_>>>()?
                    };
                }
                let experiments = all!("experiments", $experiment);
                Ok(Definitions {
                    experiments: experiments
                        .into_iter()
                        .map(Definition::in_main)
                        .collect(),
                    revisions: all!("experiment_revisions", $revision),
                    proposals: all!("experiment_proposals", $proposal),
                    audit: all!("experiment_audit_log", $audit),
                    last_audit: sql::query_scalar($last_audit).fetch_one(&self.pool).await?,
                    snapshots: all!("experiment_decision_snapshots", $snapshot),
                }
                .sorted())
            }

            pub(super) async fn copy_definitions(&self, rows: &[Definition]) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                $copy(&mut tx, rows).await?;
                Self::fence_assignments(&mut tx, rows).await?;
                sql::commit(tx).await?;
                Ok(())
            }

            async fn fence_assignments(
                tx: &mut sqlx::Transaction<'_, $db>,
                rows: &[Definition],
            ) -> Result<()> {
                for row in rows {
                    sql::query(
                        "UPDATE session_experiment_assignments SET exposure_state='fenced' \
                         WHERE experiment_id=$1 AND arm_id IS NOT NULL AND experiment_revision<$2 \
                         AND exposure_state<>'fenced'",
                    )
                    .bind(&row.record.id)
                    .bind(row.fenced_below)
                    .execute(&mut **tx)
                    .await?;
                }
                Ok(())
            }

            pub(super) async fn restore_definitions(&self, rows: &Definitions) -> Result<()> {
                let mut tx = sql::begin(&self.pool).await?;
                $copy(&mut tx, &rows.experiments).await?;
                Self::fence_assignments(&mut tx, &rows.experiments).await?;
                for row in &rows.revisions {
                    sql::query(
                        "INSERT INTO experiment_revisions \
                         (experiment_id, revision, spec_sha256, spec_json, created_at_ms) \
                         VALUES ($1,$2,$3,$4,$5) ON CONFLICT DO NOTHING",
                    )
                    .bind(&row.experiment_id)
                    .bind(row.revision)
                    .bind(&row.spec_sha256)
                    .bind(&row.spec_json)
                    .bind(row.created_at_ms)
                    .execute(&mut *tx)
                    .await?;
                }
                Self::restore_decisions(&mut tx, rows).await?;
                if rows.last_audit > 0 {
                    // The next entry must not get an ID that was in use.
                    let forget: Option<&str> = $forget_last_audit;
                    if let Some(statement) = forget {
                        sql::query(statement).execute(&mut *tx).await?;
                    }
                    sql::query($set_last_audit)
                        .bind(rows.last_audit)
                        .execute(&mut *tx)
                        .await?;
                }
                sql::commit(tx).await?;
                Ok(())
            }

            /// Proposals, the audit log and decision snapshots.
            async fn restore_decisions(
                tx: &mut sqlx::Transaction<'_, $db>,
                rows: &Definitions,
            ) -> Result<()> {
                for row in &rows.proposals {
                    sql::query(
                        "INSERT INTO experiment_proposals \
                         (proposal_id, experiment_id, owner_user_id, expected_revision, spec_sha256, \
                          transition_action, payload_json, proposer_kind, proposer_session_id, \
                          origin_principal_json, state, approver_kind, operation_id, receipt_json, \
                          created_at_ms, resolved_at_ms) \
                         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13,$14,$15,$16) \
                         ON CONFLICT (proposal_id) DO UPDATE SET state=excluded.state, \
                          approver_kind=excluded.approver_kind, operation_id=excluded.operation_id, \
                          receipt_json=excluded.receipt_json, resolved_at_ms=excluded.resolved_at_ms",
                    )
                    .bind(&row.proposal_id)
                    .bind(&row.experiment_id)
                    .bind(&row.owner_user_id)
                    .bind(row.expected_revision)
                    .bind(&row.spec_sha256)
                    .bind(row.transition_action.as_str())
                    .bind(&row.payload_json)
                    .bind(&row.proposer_kind)
                    .bind(row.proposer_session_id.as_deref())
                    .bind(&row.origin_principal_json)
                    .bind(row.state.as_str())
                    .bind(row.approver_kind.as_deref())
                    .bind(row.operation_id.as_deref())
                    .bind(row.receipt_json.as_deref())
                    .bind(row.created_at_ms)
                    .bind(row.resolved_at_ms)
                    .execute(&mut **tx)
                    .await?;
                }
                for row in &rows.audit {
                    sql::query(
                        "INSERT INTO experiment_audit_log \
                         (id, experiment_id, actor_kind, actor_session_id, origin_principal_json, \
                          operation_id, before_revision, after_revision, action, \
                          change_summary_json, reason, ts_ms) \
                         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12) ON CONFLICT DO NOTHING",
                    )
                    .bind(row.id)
                    .bind(&row.experiment_id)
                    .bind(&row.actor_kind)
                    .bind(row.actor_session_id.as_deref())
                    .bind(&row.origin_principal_json)
                    .bind(row.operation_id.as_deref())
                    .bind(row.before_revision)
                    .bind(row.after_revision)
                    .bind(&row.action)
                    .bind(&row.change_summary_json)
                    .bind(&row.reason)
                    .bind(row.ts_ms)
                    .execute(&mut **tx)
                    .await?;
                }
                for row in &rows.snapshots {
                    sql::query(
                        "INSERT INTO experiment_decision_snapshots \
                         (snapshot_id, experiment_id, owner_user_hash, experiment_revision, \
                          analysis_version, cutoff_ms, cohort_counts_json, missingness_json, \
                          srm_json, stats_json, verdict, reasons_json, created_at_ms) \
                         VALUES ($1,$2,$3,$4,$5,$6,$7,$8,$9,$10,$11,$12,$13) ON CONFLICT DO NOTHING",
                    )
                    .bind(&row.snapshot_id)
                    .bind(&row.experiment_id)
                    .bind(&row.owner_user_hash)
                    .bind(row.experiment_revision)
                    .bind(&row.analysis_version)
                    .bind(row.cutoff_ms)
                    .bind(&row.cohort_counts_json)
                    .bind(&row.missingness_json)
                    .bind(&row.srm_json)
                    .bind(&row.stats_json)
                    .bind(&row.verdict)
                    .bind(&row.reasons_json)
                    .bind(row.created_at_ms)
                    .execute(&mut **tx)
                    .await?;
                }
                Ok(())
            }
        }
    };
}

impl_definitions_backend!(
    PostgresStorage,
    sqlx::Postgres,
    copy_definitions_pg,
    decode_experiment_row_pg,
    decode_revision_row_pg,
    decode_proposal_row_pg,
    decode_audit_row_pg,
    decode_snapshot_row_pg,
    "SELECT CASE WHEN is_called THEN last_value ELSE 0 END FROM experiment_audit_log_id_seq",
    None,
    "SELECT setval('experiment_audit_log_id_seq', $1)"
);

impl_definitions_backend!(
    SqliteStorage,
    sqlx::Sqlite,
    copy_definitions_sqlite,
    decode_experiment_row_sqlite,
    decode_revision_row_sqlite,
    decode_proposal_row_sqlite,
    decode_audit_row_sqlite,
    decode_snapshot_row_sqlite,
    "SELECT COALESCE(MAX(seq),0) FROM sqlite_sequence WHERE name='experiment_audit_log'",
    Some("DELETE FROM sqlite_sequence WHERE name='experiment_audit_log'"),
    "INSERT INTO sqlite_sequence(name,seq) VALUES('experiment_audit_log',$1)"
);
