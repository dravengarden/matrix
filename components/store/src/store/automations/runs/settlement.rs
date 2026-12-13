//! Run state transitions, launch binding, stop fencing, report recording,
//! atomic triage `mark_seen`, and uniform-lock-order terminal settlement.

use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};

use super::super::queries::{AUTOMATION_COLS, AutomationRow};
use super::super::types::{
    AutomationRunRecord, AutomationState, BindRunLaunchInput, RecordRunReportInput, RunState,
    SettleRunInput, SettleRunResult, TriggerSource,
};
use super::{RUN_COLS, RunRow};
use crate::store::{PostgresStorage, SqliteStorage};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MarkSeenOutcome {
    Marked,
    AlreadySeen,
    NotTerminal,
    NotFound,
}

macro_rules! automation_settlement_impl {
    ($storage:ty, $db:ty, $begin:literal, $max_fn:literal, $for_update:literal) => {
        impl $storage {
            pub(in crate::store::automations) async fn transition_automation_run_state(
                &self,
                run_id: &str,
                from_states: &[RunState],
                to_state: RunState,
                now_ms: i64,
            ) -> Result<bool> {
                ensure!(!from_states.is_empty(), "from_states must not be empty");
                let placeholders: Vec<String> = (0..from_states.len())
                    .map(|idx| format!("${}", idx + 4))
                    .collect();
                let sql = format!(
                    "UPDATE automation_runs \
                     SET state = $1, \
                         started_at_ms = CASE WHEN started_at_ms IS NULL \
                                               AND $1 IN ('preflight_running', 'session_starting', 'running') \
                                              THEN $2 ELSE started_at_ms END, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $3 AND state IN ({})",
                    $max_fn,
                    placeholders.join(", ")
                );
                let mut q = sql::query(&sql)
                    .bind(to_state.as_str())
                    .bind(now_ms)
                    .bind(run_id);
                for st in from_states {
                    q = q.bind(st.as_str());
                }
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "automations::transition_run").await?;
                if matches!(
                    to_state,
                    RunState::Admitted
                        | RunState::PreflightRunning
                        | RunState::SessionStarting
                        | RunState::Running
                ) {
                    self.verify_run_tx(&mut tx, run_id).await?;
                }
                let res = q.execute(&mut *tx).await?;
                sql::commit(tx).await?;
                Ok(res.rows_affected() > 0)
            }

            /// Persist deferral while preserving any previously committed `defer_expires_at_ms`.
            pub(in crate::store::automations) async fn defer_automation_run(
                &self,
                run_id: &str,
                defer_state: RunState,
                deferred_until_ms: i64,
                defer_expires_at_ms: i64,
                reason: &str,
                now_ms: i64,
            ) -> Result<bool> {
                ensure!(
                    matches!(
                        defer_state,
                        RunState::DeferredQuota | RunState::DeferredCapacity
                    ),
                    "defer_state must be deferred_quota or deferred_capacity"
                );
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = $1, deferred_until_ms = $2, \
                         defer_expires_at_ms = COALESCE(defer_expires_at_ms, $3), \
                         defer_attempts = defer_attempts + 1, defer_reason = $4, \
                         started_at_ms = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE id = $6 AND state IN ( \
                         'admitted', 'deferred_quota', 'deferred_capacity', \
                         'preflight_running', 'session_starting' \
                     )",
                    $max_fn
                ))
                .bind(defer_state.as_str())
                .bind(deferred_until_ms)
                .bind(defer_expires_at_ms)
                .bind(reason)
                .bind(now_ms)
                .bind(run_id)
                .execute(&self.pool)
                .await?;
                Ok(res.rows_affected() > 0)
            }

            /// Move an active run into `stopping` and record a durable Machine stop fence
            /// without releasing its primary slot until quiescence is confirmed.
            pub(in crate::store::automations) async fn request_stop_automation_run(
                &self,
                run_id: &str,
                reason: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let Some(automation_id) = sql::query_scalar::<_, String>(
                    "SELECT automation_id FROM automation_runs WHERE id = $1",
                )
                .bind(run_id)
                .fetch_optional(&self.pool)
                .await?
                else {
                    return Ok(false);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::request_stop_automation_run").await?;
                // Uniform lock order: automations -> automation_runs.
                let auto_lock = format!("SELECT id FROM automations WHERE id = $1{}", $for_update);
                let _ = sql::query(&auto_lock)
                    .bind(&automation_id)
                    .fetch_optional(&mut *tx)
                    .await?;
                let run_sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs WHERE id = $1{}",
                    $for_update
                );
                let Some(row) = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(run_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(false);
                };
                let run = row.decode()?;
                if run.state.is_terminal() || matches!(run.state, RunState::Stopping | RunState::Settling) {
                    sql::commit(tx).await?;
                    return Ok(false);
                }
                sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'stopping', \
                         stop_requested_at_ms = COALESCE(stop_requested_at_ms, $1), \
                         stop_reason = COALESCE(stop_reason, $2), \
                         updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $3",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(reason)
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
                sql::query(
                    "INSERT INTO automation_machine_fences ( \
                        run_id, machine_id, fence_kind, state, created_at_ms, updated_at_ms \
                     ) VALUES ($1, $2, 'stop_run', 'pending', $3, $3) \
                     ON CONFLICT (run_id) DO UPDATE SET \
                        fence_kind = 'stop_run', state = 'pending', updated_at_ms = EXCLUDED.updated_at_ms",
                )
                .bind(run_id)
                .bind(&run.execution_machine_id)
                .bind(now_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(true)
            }

            /// Atomically bind durable launch identities (`session_id`, `turn_id`,
            /// `worker_epoch`, `command_id`, signed digests) and CAS `session_starting -> running`,
            /// verifying the Automation's live `pause_epoch` under lock.
            pub(in crate::store::automations) async fn bind_automation_run_launch(
                &self,
                input: &BindRunLaunchInput<'_>,
            ) -> Result<bool> {
                let Some(automation_id) = sql::query_scalar::<_, String>(
                    "SELECT automation_id FROM automation_runs WHERE id = $1",
                )
                .bind(input.run_id)
                .fetch_optional(&self.pool)
                .await?
                else {
                    return Ok(false);
                };
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::bind_automation_run_launch").await?;
                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1{}",
                    $for_update
                );
                let automation = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&automation_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                if automation.pause_epoch != input.expected_pause_epoch
                    || automation.circuit_open_latched
                    || matches!(
                        automation.state,
                        AutomationState::Archived | AutomationState::CircuitOpen
                    )
                {
                    sql::commit(tx).await?;
                    return Ok(false);
                }

                self.verify_run_tx(&mut tx, input.run_id).await?;
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET session_id = $1, active_turn_id = $2, worker_epoch = $3, \
                         command_id = $4, provider_generation_digest = $5, \
                         target_executor_digest = $6, workspace_incarnation_id = $7, \
                         base_state_version = $8, state = 'running', \
                         started_at_ms = $9, \
                         updated_at_ms = {}(updated_at_ms + 1, $9) \
                     WHERE id = $10 AND pause_epoch = $11 \
                       AND state IN ('admitted', 'preflight_running', 'session_starting')",
                    $max_fn
                ))
                .bind(input.session_id)
                .bind(input.turn_id)
                .bind(input.worker_epoch)
                .bind(input.command_id)
                .bind(input.provider_generation_digest)
                .bind(input.target_executor_digest)
                .bind(input.workspace_incarnation_id)
                .bind(input.base_state_version)
                .bind(input.now_ms)
                .bind(input.run_id)
                .bind(input.expected_pause_epoch)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(res.rows_affected() == 1)
            }

            pub(in crate::store::automations) async fn record_automation_run_report(
                &self,
                input: &RecordRunReportInput<'_>,
            ) -> Result<bool> {
                ensure!(!input.headline.contains('\0'), "NUL byte in headline");
                ensure!(!input.outcome_json.contains('\0'), "NUL byte in outcome_json");
                if let Some(s) = input.summary_md {
                    ensure!(!s.contains('\0'), "NUL byte in summary_md");
                }
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET headline = $1, summary_md = $2, outcome_json = $3, \
                         artifacts_json = $4, unstructured = FALSE, \
                         updated_at_ms = {}(updated_at_ms + 1, $5) \
                     WHERE id = $6 AND active_turn_id = $7 \
                       AND state IN ('running', 'awaiting_input', 'settling')",
                    $max_fn
                ))
                .bind(input.headline)
                .bind(input.summary_md)
                .bind(input.outcome_json)
                .bind(input.artifacts_json)
                .bind(input.now_ms)
                .bind(input.run_id)
                .bind(input.turn_id)
                .execute(&self.pool)
                .await?;
                Ok(res.rows_affected() > 0)
            }

            /// Record a malformed outcome report attempt so `TurnEnd` settles as
            /// `failed` (`malformed_outcome_payload`) rather than falling back to
            /// `default_on_unparsed`.
            pub(in crate::store::automations) async fn mark_automation_run_malformed_outcome(
                &self,
                run_id: &str,
                turn_id: &str,
                detail: &str,
                now_ms: i64,
            ) -> Result<bool> {
                let clean: String = detail.chars().filter(|c| *c != '\0').take(512).collect();
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET malformed_outcome_attempted = TRUE, \
                         error_code = 'malformed_outcome_payload', \
                         error_detail = $1, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $3 AND active_turn_id = $4 \
                       AND state IN ('running', 'awaiting_input', 'settling')",
                    $max_fn
                ))
                .bind(&clean)
                .bind(now_ms)
                .bind(run_id)
                .bind(turn_id)
                .execute(&self.pool)
                .await?;
                Ok(res.rows_affected() > 0)
            }

            /// Atomically mark a triage-eligible terminal run seen for the exact
            /// `(owner_user_id, automation_id, run_id)` tuple before resolving intents.
            pub(in crate::store::automations) async fn mark_automation_run_seen(
                &self,
                owner_user_id: &str,
                automation_id: &str,
                run_id: &str,
                now_ms: i64,
            ) -> Result<MarkSeenOutcome> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::mark_automation_run_seen").await?;
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET seen_at_ms = $1, updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $2 AND automation_id = $3 AND owner_user_id = $4 \
                       AND state IN ('completed', 'needs_attention', 'failed') \
                       AND seen_at_ms IS NULL",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(run_id)
                .bind(automation_id)
                .bind(owner_user_id)
                .execute(&mut *tx)
                .await?;

                if res.rows_affected() == 1 {
                    sql::query(
                        "UPDATE automation_notification_intents \
                         SET state = 'resolved' \
                         WHERE run_id = $1 AND automation_id = $2 \
                           AND owner_user_id = $3 AND state IN ('pending', 'expanded')",
                    )
                    .bind(run_id)
                    .bind(automation_id)
                    .bind(owner_user_id)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(MarkSeenOutcome::Marked);
                }

                // Diagnose why zero rows updated without mutating anything.
                let info: Option<(String, Option<i64>)> = sql::query_as(
                    "SELECT state, seen_at_ms FROM automation_runs \
                     WHERE id = $1 AND automation_id = $2 AND owner_user_id = $3",
                )
                .bind(run_id)
                .bind(automation_id)
                .bind(owner_user_id)
                .fetch_optional(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                let Some((state_str, seen_at)) = info else {
                    return Ok(MarkSeenOutcome::NotFound);
                };
                if seen_at.is_some() {
                    return Ok(MarkSeenOutcome::AlreadySeen);
                }
                let state = RunState::parse(&state_str)?;
                if !state.is_triage_worthy() {
                    return Ok(MarkSeenOutcome::NotTerminal);
                }
                Ok(MarkSeenOutcome::AlreadySeen)
            }

            #[allow(clippy::too_many_lines)]
            pub(in crate::store::automations) async fn settle_automation_run_terminal(
                &self,
                input: &SettleRunInput,
            ) -> Result<SettleRunResult> {
                ensure!(
                    input.terminal_state.is_terminal(),
                    "terminal_state must be a terminal RunState"
                );
                // Pre-read automation_id unlocked so lock acquisition ALWAYS follows
                // uniform order: automations -> automation_runs.
                let automation_id: String = sql::query_scalar(
                    "SELECT automation_id FROM automation_runs WHERE id = $1",
                )
                .bind(&input.run_id)
                .fetch_one(&self.pool)
                .await?;

                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::settle_automation_run_terminal").await?;
                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1{}",
                    $for_update
                );
                let automation = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&automation_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;

                let run_sql = format!(
                    "SELECT {RUN_COLS} FROM automation_runs WHERE id = $1{}",
                    $for_update
                );
                let current = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(&input.run_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                if current.state.is_terminal() {
                    sql::commit(tx).await?;
                    return Ok(SettleRunResult {
                        settled: false,
                        run: current,
                        circuit_opened: false,
                        promoted_followup_run_id: None,
                    });
                }

                let upd = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = $1, headline = COALESCE($2, headline), \
                         summary_md = COALESCE($3, summary_md), \
                         outcome_json = COALESCE($4, outcome_json), \
                         artifacts_json = COALESCE($5, artifacts_json), \
                         unstructured = $6, usage_json = COALESCE($7, usage_json), \
                         error_code = COALESCE($8, error_code), \
                         error_detail = COALESCE($9, error_detail), \
                         committed_state_version = COALESCE($10, committed_state_version), \
                         state_disposition = COALESCE($11, state_disposition), \
                         finished_at_ms = $12, updated_at_ms = {}(updated_at_ms + 1, $12) \
                     WHERE id = $13",
                    $max_fn
                ))
                .bind(input.terminal_state.as_str())
                .bind(&input.headline)
                .bind(&input.summary_md)
                .bind(&input.outcome_json)
                .bind(&input.artifacts_json)
                .bind(input.unstructured)
                .bind(&input.usage_json)
                .bind(&input.error_code)
                .bind(&input.error_detail)
                .bind(input.committed_state_version)
                .bind(input.state_disposition.map(super::super::types::StateDisposition::as_str))
                .bind(input.now_ms)
                .bind(&input.run_id)
                .execute(&mut *tx)
                .await?;
                ensure!(upd.rows_affected() == 1, "run_settlement_conflict");

                // Stop fences remain pending until explicitly confirmed after Machine
                // quiescence acknowledgement (`confirm_automation_fence`).
                let (circuit_opened, new_state_ver) =
                    Self::update_automation_on_settle_tx(&mut tx, &automation, &current, input)
                        .await?;
                Self::insert_notification_intent_tx(&mut tx, &current, input).await?;

                let promoted_followup_run_id = if circuit_opened
                    || automation.circuit_open_latched
                    || matches!(
                        automation.state,
                        AutomationState::Paused
                            | AutomationState::CircuitOpen
                            | AutomationState::Archived
                    ) {
                    // Explicitly cancel any queued follow-up when circuit opens or Automation stopped.
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'cancelled', error_code = $1, \
                             finished_at_ms = $2, updated_at_ms = {}(updated_at_ms + 1, $2) \
                         WHERE automation_id = $3 AND state = 'queued_followup'",
                        $max_fn
                    ))
                    .bind(if circuit_opened || automation.circuit_open_latched {
                        "circuit_opened"
                    } else {
                        "automation_not_active"
                    })
                    .bind(input.now_ms)
                    .bind(&current.automation_id)
                    .execute(&mut *tx)
                    .await?;
                    None
                } else {
                    self.promote_queued_followup_tx(
                        &mut tx,
                        &current.automation_id,
                        new_state_ver,
                        input.now_ms,
                    )
                    .await?
                };

                let settled_run = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(&input.run_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                sql::commit(tx).await?;
                Ok(SettleRunResult {
                    settled: true,
                    run: settled_run,
                    circuit_opened,
                    promoted_followup_run_id,
                })
            }

            async fn insert_notification_intent_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                current: &AutomationRunRecord,
                input: &SettleRunInput,
            ) -> Result<()> {
                let (Some(category), Some(expires_at_ms)) =
                    (input.notify_category.as_deref(), input.notify_expires_at_ms)
                else {
                    return Ok(());
                };
                let dedupe_key = format!("auto:{}:{category}", current.id);
                let headline = input
                    .headline
                    .as_deref()
                    .or(current.headline.as_deref())
                    .unwrap_or("Automation finished");
                sql::query(
                    "INSERT INTO automation_notification_intents ( \
                        dedupe_key, owner_user_id, automation_id, run_id, category, \
                        headline, due_at_ms, expires_at_ms, state, created_at_ms \
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7, $8, 'pending', $7) \
                     ON CONFLICT (dedupe_key) DO NOTHING",
                )
                .bind(&dedupe_key)
                .bind(&current.owner_user_id)
                .bind(&current.automation_id)
                .bind(&current.id)
                .bind(category)
                .bind(headline)
                .bind(input.now_ms)
                .bind(expires_at_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            async fn update_automation_on_settle_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &super::super::types::AutomationRecord,
                run: &AutomationRunRecord,
                input: &SettleRunInput,
            ) -> Result<(bool, i64)> {
                let new_failures = match input.terminal_state {
                    RunState::Failed => automation.consecutive_failures.saturating_add(1),
                    RunState::Completed | RunState::Quiet | RunState::NeedsAttention => 0,
                    _ => automation.consecutive_failures,
                };
                let open_circuit = automation.state == AutomationState::Active
                    && input.terminal_state == RunState::Failed
                    && new_failures >= input.max_consecutive_failures;
                let next_state = if open_circuit {
                    AutomationState::CircuitOpen
                } else {
                    automation.state
                };
                let next_latch = automation.circuit_open_latched || open_circuit;

                // Fence cursor updates to non-manual runs matching active revision & pause epoch!
                let can_advance_cursor = !open_circuit
                    && !next_latch
                    && run.trigger_source != TriggerSource::Manual
                    && automation.state == AutomationState::Active
                    && automation.active_revision_id.as_deref() == Some(run.revision_id.as_str())
                    && automation.pause_epoch == run.pause_epoch;

                let (next_slot, next_due, next_anchor) = if open_circuit || next_latch {
                    (None, None, automation.schedule_anchor_ms)
                } else if can_advance_cursor
                    && let Some((slot, due)) = input.next_slot_after_completion
                {
                    let anchor = if input.update_schedule_anchor {
                        Some(input.now_ms)
                    } else {
                        automation.schedule_anchor_ms
                    };
                    (Some(slot), Some(due), anchor)
                } else {
                    (
                        automation.next_slot_at_ms,
                        automation.next_due_at_ms,
                        automation.schedule_anchor_ms,
                    )
                };

                let new_state_ver = input
                    .committed_state_version
                    .map_or(automation.state_version, |v| {
                        v.max(automation.state_version)
                    });
                let new_state_digest = input
                    .state_digest
                    .as_deref()
                    .unwrap_or(&automation.state_digest);

                sql::query(&format!(
                    "UPDATE automations \
                     SET state = $1, circuit_open_latched = $2, last_run_id = $3, \
                         consecutive_failures = $4, schedule_anchor_ms = $5, \
                         next_slot_at_ms = $6, next_due_at_ms = $7, \
                         state_version = $8, state_digest = $9, \
                         updated_at_ms = {}(updated_at_ms + 1, $10) \
                     WHERE id = $11",
                    $max_fn
                ))
                .bind(next_state.as_str())
                .bind(next_latch)
                .bind(&run.id)
                .bind(new_failures)
                .bind(next_anchor)
                .bind(next_slot)
                .bind(next_due)
                .bind(new_state_ver)
                .bind(new_state_digest)
                .bind(input.now_ms)
                .bind(&automation.id)
                .execute(&mut **tx)
                .await?;
                Ok((open_circuit, new_state_ver))
            }

            async fn promote_queued_followup_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                automation_id: &str,
                current_state_version: i64,
                now_ms: i64,
            ) -> Result<Option<String>> {
                let queued_id: Option<String> = sql::query_scalar(&format!(
                    "SELECT id FROM automation_runs \
                     WHERE automation_id = $1 AND state = 'queued_followup' \
                     ORDER BY id ASC LIMIT 1{}",
                    $for_update
                ))
                .bind(automation_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(queued_id) = queued_id else {
                    return Ok(None);
                };
                if let Err(error) = self.verify_run_tx(tx, &queued_id).await {
                    if crate::store::automations::binding_refused(&error) {
                        return Ok(None);
                    }
                    return Err(error);
                }
                let res = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'admitted', base_state_version = $1, started_at_ms = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $3 AND state = 'queued_followup'",
                    $max_fn
                ))
                .bind(current_state_version)
                .bind(now_ms)
                .bind(&queued_id)
                .execute(&mut **tx)
                .await?;
                Ok((res.rows_affected() == 1).then_some(queued_id))
            }
        }
    };
}

automation_settlement_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "GREATEST",
    " FOR UPDATE"
);
automation_settlement_impl!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE", "MAX", "");
