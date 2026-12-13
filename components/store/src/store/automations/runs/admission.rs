//! Transactional admission, overlap arbitration, capacity locks, deferred
//! re-admission, and durable admitted-work claiming (`docs/automations.md` §5).
//!
//! Uniform PostgreSQL lock order enforced in every transaction:
//! 1. `automation_capacity_locks` (sorted: `"global"` < `"account:..."` < `"auto:..."`)
//! 2. `automations` (`FOR UPDATE`)
//! 3. `automation_runs` (`ORDER BY id ASC FOR UPDATE`)

use crate::store::observed_sql as sql;
use anyhow::{Result, ensure};

use super::super::queries::{AUTOMATION_COLS, AutomationRow, REVISION_COLS, RevisionRow};
use super::super::types::{
    AdmissionLimits, AdmitManualRunInput, AdmitRunOutcome, AutomationRecord,
    AutomationRevisionRecord, AutomationRunRecord, AutomationState, ClaimScheduledSlotInput,
    RunState, TriggerSource,
};
use super::{RUN_COLS, RunRow};
use crate::store::{PostgresStorage, SqliteStorage};

const CAPACITY_DEFER_WINDOW_MS: i64 = 30 * 60_000;
const CAPACITY_DEFER_INITIAL_BACKOFF_MS: i64 = 60_000;

struct InsertRunParams<'a> {
    run_id: &'a str,
    automation: &'a AutomationRecord,
    revision: &'a AutomationRevisionRecord,
    trigger_source: TriggerSource,
    scheduled_slot_ms: Option<i64>,
    due_at_ms: Option<i64>,
    state: RunState,
    deferred_until_ms: Option<i64>,
    defer_expires_at_ms: Option<i64>,
    defer_reason: Option<&'a str>,
    error_code: Option<&'a str>,
    now_ms: i64,
}

fn check_manual_runnable_block(
    automation: &AutomationRecord,
    input: &AdmitManualRunInput,
) -> Option<AdmitRunOutcome> {
    if automation.circuit_open_latched
        || matches!(
            automation.state,
            AutomationState::PendingApproval
                | AutomationState::Paused
                | AutomationState::CircuitOpen
                | AutomationState::Archived
        )
    {
        return Some(AdmitRunOutcome::NotRunnable {
            reason: if automation.circuit_open_latched
                || automation.state == AutomationState::CircuitOpen
            {
                "circuit_open".to_owned()
            } else {
                format!("automation_state_{}", automation.state.as_str())
            },
        });
    }
    if automation.active_revision_id.is_none() {
        return Some(AdmitRunOutcome::NotRunnable {
            reason: "no_approved_revision".to_owned(),
        });
    }
    if let Some(last_manual) = automation.last_manual_run_at_ms {
        let elapsed = input.now_ms.saturating_sub(last_manual);
        if elapsed < input.limits.manual_run_min_interval_ms {
            return Some(AdmitRunOutcome::RateLimited {
                retry_after_ms: input
                    .limits
                    .manual_run_min_interval_ms
                    .saturating_sub(elapsed),
            });
        }
    }
    None
}

macro_rules! automation_admission_impl {
    ($storage:ty, $db:ty, $begin:literal, $max_fn:literal, $for_update:literal) => {
        impl $storage {
            pub(in crate::store::automations) async fn lock_capacity_rows_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                account_id: &str,
                automation_id: &str,
                now_ms: i64,
            ) -> Result<()> {
                let mut keys = vec!["global".to_owned(), format!("auto:{automation_id}")];
                if !account_id.is_empty() {
                    keys.push(format!("account:{account_id}"));
                }
                keys.sort();
                keys.dedup();
                for key in keys {
                    Self::lock_key_tx(tx, &key, now_ms).await?;
                }
                Ok(())
            }

            async fn insert_run_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                p: &InsertRunParams<'_>,
            ) -> Result<AutomationRunRecord> {
                let finished = p.state.is_terminal().then_some(p.now_ms);
                let account = p.revision.provider_account_id.as_deref().unwrap_or("");
                sql::query(
                    "INSERT INTO automation_runs ( \
                        id, automation_id, revision_id, owner_user_id, trigger_source, \
                        scheduled_slot_ms, due_at_ms, pause_epoch, provider_account_id, \
                        execution_machine_id, runtime_machine_id, state, deferred_until_ms, \
                        defer_expires_at_ms, defer_reason, base_state_version, error_code, \
                        created_at_ms, finished_at_ms, updated_at_ms \
                     ) VALUES ( \
                        $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, $14, $15, \
                        $16, $17, $18, $19, $18 \
                     )",
                )
                .bind(p.run_id)
                .bind(&p.automation.id)
                .bind(&p.revision.id)
                .bind(&p.automation.owner_user_id)
                .bind(p.trigger_source.as_str())
                .bind(p.scheduled_slot_ms)
                .bind(p.due_at_ms)
                .bind(p.automation.pause_epoch)
                .bind(account)
                .bind(&p.revision.execution_machine_id)
                .bind(&p.revision.runtime_machine_id)
                .bind(p.state.as_str())
                .bind(p.deferred_until_ms)
                .bind(p.defer_expires_at_ms)
                .bind(p.defer_reason)
                .bind(p.automation.state_version)
                .bind(p.error_code)
                .bind(p.now_ms)
                .bind(finished)
                .execute(&mut **tx)
                .await?;
                let sql = format!("SELECT {RUN_COLS} FROM automation_runs WHERE id = $1");
                sql::query_as::<_, RunRow>(&sql)
                    .bind(p.run_id)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()
            }

            async fn check_capacity_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                account_id: &str,
                exclude_run_id: Option<&str>,
                limits: AdmissionLimits,
            ) -> Result<Option<&'static str>> {
                let global_active: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM automation_runs \
                     WHERE state IN ( \
                         'admitted', 'preflight_running', 'session_starting', \
                         'running', 'awaiting_input', 'stopping', 'settling' \
                     ) AND id <> $1",
                )
                .bind(exclude_run_id.unwrap_or(""))
                .fetch_one(&mut **tx)
                .await?;
                if global_active >= limits.max_concurrent_runs {
                    return Ok(Some("global_concurrency_limit"));
                }
                if !account_id.is_empty() {
                    let acct_active: i64 = sql::query_scalar(
                        "SELECT COUNT(*) FROM automation_runs \
                         WHERE provider_account_id = $1 \
                           AND state IN ( \
                               'admitted', 'preflight_running', 'session_starting', \
                               'running', 'awaiting_input', 'stopping', 'settling' \
                           ) AND id <> $2",
                    )
                    .bind(account_id)
                    .bind(exclude_run_id.unwrap_or(""))
                    .fetch_one(&mut **tx)
                    .await?;
                    if acct_active >= limits.max_concurrent_per_account {
                        return Ok(Some("account_concurrency_limit"));
                    }
                }
                Ok(None)
            }

            #[allow(clippy::too_many_arguments)]
            async fn handle_overlap_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                revision: &AutomationRevisionRecord,
                existing_id: String,
                existing_state: RunState,
                existing_machine_id: String,
                trigger_source: TriggerSource,
                scheduled_slot_ms: Option<i64>,
                due_at_ms: Option<i64>,
                overlap_policy: &str,
                now_ms: i64,
            ) -> Result<std::result::Result<Option<String>, AdmitRunOutcome>> {
                match overlap_policy {
                    "queue_one" => {
                        let queued: Option<String> = sql::query_scalar(
                            "SELECT id FROM automation_runs \
                             WHERE automation_id = $1 AND state = 'queued_followup' LIMIT 1",
                        )
                        .bind(&automation.id)
                        .fetch_optional(&mut **tx)
                        .await?;
                        if queued.is_some() {
                            let run = Self::insert_run_tx(
                                tx,
                                &InsertRunParams {
                                    run_id: &crate::model::short_id::mint_l("arun"),
                                    automation,
                                    revision,
                                    trigger_source,
                                    scheduled_slot_ms,
                                    due_at_ms,
                                    state: RunState::Skipped,
                                    deferred_until_ms: None,
                                    defer_expires_at_ms: None,
                                    defer_reason: None,
                                    error_code: Some("overlap_queue_full"),
                                    now_ms,
                                },
                            )
                            .await?;
                            return Ok(Err(AdmitRunOutcome::SkippedOverlap { run }));
                        }
                        let run = Self::insert_run_tx(
                            tx,
                            &InsertRunParams {
                                run_id: &crate::model::short_id::mint_l("arun"),
                                automation,
                                revision,
                                trigger_source: TriggerSource::QueuedFollowup,
                                scheduled_slot_ms,
                                due_at_ms,
                                state: RunState::QueuedFollowup,
                                deferred_until_ms: None,
                                defer_expires_at_ms: None,
                                defer_reason: None,
                                error_code: None,
                                now_ms,
                            },
                        )
                        .await?;
                        Ok(Err(AdmitRunOutcome::QueuedFollowup {
                            run,
                            stopping_previous_run_id: None,
                        }))
                    }
                    "cancel_previous" => {
                        Self::handle_cancel_previous_tx(
                            tx,
                            automation,
                            revision,
                            existing_id,
                            existing_state,
                            existing_machine_id,
                            trigger_source,
                            scheduled_slot_ms,
                            due_at_ms,
                            now_ms,
                        )
                        .await
                    }
                    _ => {
                        let run = Self::insert_run_tx(
                            tx,
                            &InsertRunParams {
                                run_id: &crate::model::short_id::mint_l("arun"),
                                automation,
                                revision,
                                trigger_source,
                                scheduled_slot_ms,
                                due_at_ms,
                                state: RunState::Skipped,
                                deferred_until_ms: None,
                                defer_expires_at_ms: None,
                                defer_reason: None,
                                error_code: Some("overlap_skipped"),
                                now_ms,
                            },
                        )
                        .await?;
                        Ok(Err(AdmitRunOutcome::SkippedOverlap { run }))
                    }
                }
            }

            #[allow(clippy::too_many_arguments)]
            async fn handle_cancel_previous_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                revision: &AutomationRevisionRecord,
                existing_id: String,
                existing_state: RunState,
                existing_machine_id: String,
                trigger_source: TriggerSource,
                scheduled_slot_ms: Option<i64>,
                due_at_ms: Option<i64>,
                now_ms: i64,
            ) -> Result<std::result::Result<Option<String>, AdmitRunOutcome>> {
                if !existing_state.has_started_execution() {
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'cancelled', error_code = 'cancelled_by_overlap', \
                             finished_at_ms = $1, updated_at_ms = {}(updated_at_ms + 1, $1) \
                         WHERE id = $2",
                        $max_fn
                    ))
                    .bind(now_ms)
                    .bind(&existing_id)
                    .execute(&mut **tx)
                    .await?;
                    return Ok(Ok(Some(existing_id)));
                }
                sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'stopping', \
                         stop_requested_at_ms = COALESCE(stop_requested_at_ms, $1), \
                         stop_reason = COALESCE(stop_reason, 'cancelled_by_overlap'), \
                         updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $2",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(&existing_id)
                .execute(&mut **tx)
                .await?;
                sql::query(
                    "INSERT INTO automation_machine_fences ( \
                        run_id, machine_id, fence_kind, state, created_at_ms, updated_at_ms \
                     ) VALUES ($1, $2, 'stop_run', 'pending', $3, $3) \
                     ON CONFLICT (run_id) DO UPDATE SET \
                        fence_kind = 'stop_run', state = 'pending', updated_at_ms = EXCLUDED.updated_at_ms",
                )
                .bind(&existing_id)
                .bind(&existing_machine_id)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'cancelled', error_code = 'superseded_by_newer_overlap', \
                         finished_at_ms = $1, updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE automation_id = $2 AND state = 'queued_followup'",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(&automation.id)
                .execute(&mut **tx)
                .await?;
                let replacement = Self::insert_run_tx(
                    tx,
                    &InsertRunParams {
                        run_id: &crate::model::short_id::mint_l("arun"),
                        automation,
                        revision,
                        trigger_source,
                        scheduled_slot_ms,
                        due_at_ms,
                        state: RunState::QueuedFollowup,
                        deferred_until_ms: None,
                        defer_expires_at_ms: None,
                        defer_reason: None,
                        error_code: None,
                        now_ms,
                    },
                )
                .await?;
                Ok(Err(AdmitRunOutcome::QueuedFollowup {
                    run: replacement,
                    stopping_previous_run_id: Some(existing_id),
                }))
            }

            #[allow(clippy::too_many_arguments)]
            async fn admit_under_locked_automation_tx(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                revision: &AutomationRevisionRecord,
                trigger_source: TriggerSource,
                scheduled_slot_ms: Option<i64>,
                due_at_ms: Option<i64>,
                overlap_policy: &str,
                limits: AdmissionLimits,
                now_ms: i64,
            ) -> Result<AdmitRunOutcome> {
                self.verify_revision_tx(tx, &revision.id).await?;
                let active_primary: Option<(String, String, String)> = sql::query_as(&format!(
                    "SELECT id, state, execution_machine_id FROM automation_runs \
                     WHERE automation_id = $1 \
                       AND state IN ( \
                           'admitted', 'deferred_quota', 'deferred_capacity', \
                           'preflight_running', 'session_starting', 'running', \
                           'awaiting_input', 'stopping', 'settling' \
                       ) ORDER BY id ASC LIMIT 1{}",
                    $for_update
                ))
                .bind(&automation.id)
                .fetch_optional(&mut **tx)
                .await?;

                let mut cancelled_previous_run_id = None;
                if let Some((existing_id, existing_state_str, existing_machine_id)) = active_primary
                {
                    let existing_state = RunState::parse(&existing_state_str)?;
                    match Self::handle_overlap_tx(
                        tx,
                        automation,
                        revision,
                        existing_id,
                        existing_state,
                        existing_machine_id,
                        trigger_source,
                        scheduled_slot_ms,
                        due_at_ms,
                        overlap_policy,
                        now_ms,
                    )
                    .await?
                    {
                        Ok(cancelled) => cancelled_previous_run_id = cancelled,
                        Err(outcome) => return Ok(outcome),
                    }
                }

                let account_id = revision.provider_account_id.as_deref().unwrap_or("");
                if let Some(reason) =
                    Self::check_capacity_tx(tx, account_id, None, limits).await?
                {
                    let run = Self::insert_run_tx(
                        tx,
                        &InsertRunParams {
                            run_id: &crate::model::short_id::mint_l("arun"),
                            automation,
                            revision,
                            trigger_source,
                            scheduled_slot_ms,
                            due_at_ms,
                            state: RunState::DeferredCapacity,
                            deferred_until_ms: Some(
                                now_ms.saturating_add(CAPACITY_DEFER_INITIAL_BACKOFF_MS),
                            ),
                            defer_expires_at_ms: Some(
                                now_ms.saturating_add(CAPACITY_DEFER_WINDOW_MS),
                            ),
                            defer_reason: Some(reason),
                            error_code: None,
                            now_ms,
                        },
                    )
                    .await?;
                    return Ok(AdmitRunOutcome::DeferredCapacity {
                        run,
                        reason: reason.to_owned(),
                    });
                }

                let run = Self::insert_run_tx(
                    tx,
                    &InsertRunParams {
                        run_id: &crate::model::short_id::mint_l("arun"),
                        automation,
                        revision,
                        trigger_source,
                        scheduled_slot_ms,
                        due_at_ms,
                        state: RunState::Admitted,
                        deferred_until_ms: None,
                        defer_expires_at_ms: None,
                        defer_reason: None,
                        error_code: None,
                        now_ms,
                    },
                )
                .await?;
                Ok(AdmitRunOutcome::Admitted {
                    run,
                    cancelled_previous_run_id,
                })
            }

            #[allow(clippy::too_many_lines)]
            pub(in crate::store::automations) async fn claim_scheduled_automation_slot(
                &self,
                input: &ClaimScheduledSlotInput,
            ) -> Result<AdmitRunOutcome> {
                // Pre-read account hint (unlocked) so capacity locks are acquired BEFORE
                // locking `automations` in uniform lock order.
                let account_hint: Option<String> = sql::query_scalar(
                    "SELECT r.provider_account_id FROM automations a \
                     LEFT JOIN automation_revisions r ON r.id = a.active_revision_id \
                     WHERE a.id = $1",
                )
                .bind(&input.automation_id)
                .fetch_optional(&self.pool)
                .await?
                .flatten();

                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::claim_scheduled_automation_slot").await?;
                Self::lock_capacity_rows_tx(
                    &mut tx,
                    account_hint.as_deref().unwrap_or(""),
                    &input.automation_id,
                    input.now_ms,
                )
                .await?;

                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1{}",
                    $for_update
                );
                let Some(auto_row) = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&input.automation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::NotRunnable {
                        reason: "automation_not_found".to_owned(),
                    });
                };
                let automation = auto_row.decode()?;
                if automation.state != AutomationState::Active || automation.circuit_open_latched {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::NotRunnable {
                        reason: if automation.circuit_open_latched {
                            "circuit_open".to_owned()
                        } else {
                            format!("automation_state_{}", automation.state.as_str())
                        },
                    });
                }
                // CAS active revision, pause epoch, nominal slot, and due timestamp
                // so a concurrent revision approval or pause never fires with stale math.
                if automation.active_revision_id.as_deref()
                    != Some(input.expected_revision_id.as_str())
                    || automation.pause_epoch != input.expected_pause_epoch
                    || automation.next_slot_at_ms != Some(input.expected_next_slot_at_ms)
                    || automation.next_due_at_ms != Some(input.expected_next_due_at_ms)
                {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::StaleSnapshot);
                }

                let rev_sql = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1"
                );
                let revision = sql::query_as::<_, RevisionRow>(&rev_sql)
                    .bind(&input.expected_revision_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                self.verify_revision_tx(&mut tx, &revision.id).await?;

                // If account changed relative to pre-read, ensure account lock is held too.
                let actual_acct = revision.provider_account_id.as_deref().unwrap_or("");
                if actual_acct != account_hint.as_deref().unwrap_or("") && !actual_acct.is_empty() {
                    sql::rollback(tx).await?;
                    return Ok(AdmitRunOutcome::StaleSnapshot);
                }

                let existing_slot: Option<String> = sql::query_scalar(
                    "SELECT id FROM automation_runs \
                     WHERE automation_id = $1 AND scheduled_slot_ms = $2 LIMIT 1",
                )
                .bind(&automation.id)
                .bind(input.nominal_slot_ms)
                .fetch_optional(&mut *tx)
                .await?;
                if existing_slot.is_some() {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::SlotAlreadyClaimed);
                }

                let outcome = self.admit_under_locked_automation_tx(
                    &mut tx,
                    &automation,
                    &revision,
                    TriggerSource::Scheduled,
                    Some(input.nominal_slot_ms),
                    Some(input.due_at_ms),
                    &input.overlap_policy,
                    input.limits,
                    input.now_ms,
                )
                .await?;

                // For `after_completion` triggers that got skipped on overlap,
                // advance the schedule cursor immediately so the schedule never stalls.
                let (next_slot, next_due) = match (&outcome, input.next_slot_on_skip) {
                    (AdmitRunOutcome::SkippedOverlap { .. }, Some((s, d))) => (Some(s), Some(d)),
                    _ => (input.next_slot_at_ms, input.next_due_at_ms),
                };

                sql::query(&format!(
                    "UPDATE automations \
                     SET last_scheduled_slot_ms = $1, next_slot_at_ms = $2, \
                         next_due_at_ms = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE id = $5",
                    $max_fn
                ))
                .bind(input.nominal_slot_ms)
                .bind(next_slot)
                .bind(next_due)
                .bind(input.now_ms)
                .bind(&automation.id)
                .execute(&mut *tx)
                .await?;

                sql::commit(tx).await?;
                Ok(outcome)
            }

            #[allow(clippy::too_many_lines)]
            pub(in crate::store::automations) async fn admit_manual_automation_run(
                &self,
                input: &AdmitManualRunInput,
            ) -> Result<AdmitRunOutcome> {
                let account_hint: Option<String> = sql::query_scalar(
                    "SELECT r.provider_account_id FROM automations a \
                     LEFT JOIN automation_revisions r ON r.id = a.active_revision_id \
                     WHERE a.id = $1 AND a.owner_user_id = $2",
                )
                .bind(&input.automation_id)
                .bind(&input.owner_user_id)
                .fetch_optional(&self.pool)
                .await?
                .flatten();

                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::admit_manual_automation_run").await?;
                Self::lock_capacity_rows_tx(
                    &mut tx,
                    account_hint.as_deref().unwrap_or(""),
                    &input.automation_id,
                    input.now_ms,
                )
                .await?;
                if let Some(receipt) = Self::check_receipt_tx(
                    &mut tx,
                    &input.owner_user_id,
                    &input.operation_id,
                    &input.request_hash,
                )
                .await?
                {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::Replayed {
                        response_json: receipt.response_json,
                    });
                }
                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations \
                     WHERE id = $1 AND owner_user_id = $2{}",
                    $for_update
                );
                let Some(auto_row) = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&input.automation_id)
                    .bind(&input.owner_user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::NotRunnable {
                        reason: "automation_not_found".to_owned(),
                    });
                };
                let automation = auto_row.decode()?;
                if let Some(blocked) = check_manual_runnable_block(&automation, input) {
                    sql::commit(tx).await?;
                    return Ok(blocked);
                }
                let active_rev_id = automation
                    .active_revision_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("no_approved_revision"))?;
                let rev_sql = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1"
                );
                let revision = sql::query_as::<_, RevisionRow>(&rev_sql)
                    .bind(active_rev_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                self.verify_revision_tx(&mut tx, &revision.id).await?;
                if let Some(caller) = &input.caller_placement
                    && (caller.execution_machine_id != revision.execution_machine_id
                        || caller.runtime_machine_id != revision.runtime_machine_id)
                {
                    sql::commit(tx).await?;
                    return Ok(AdmitRunOutcome::NotRunnable {
                        reason: "cross_machine_denied".to_owned(),
                    });
                }
                let actual_acct = revision.provider_account_id.as_deref().unwrap_or("");
                if actual_acct != account_hint.as_deref().unwrap_or("") && !actual_acct.is_empty() {
                    sql::rollback(tx).await?;
                    return Ok(AdmitRunOutcome::StaleSnapshot);
                }
                let outcome = self.admit_under_locked_automation_tx(
                    &mut tx,
                    &automation,
                    &revision,
                    TriggerSource::Manual,
                    None,
                    None,
                    &input.overlap_policy,
                    input.limits,
                    input.now_ms,
                )
                .await?;
                sql::query(&format!(
                    "UPDATE automations \
                     SET last_manual_run_at_ms = $1, \
                         updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $2",
                    $max_fn
                ))
                .bind(input.now_ms)
                .bind(&automation.id)
                .execute(&mut *tx)
                .await?;
                let response_json = serde_json::to_string(&outcome)?;
                Self::write_receipt_tx(
                    &mut tx,
                    &input.owner_user_id,
                    &input.operation_id,
                    "run_now",
                    &input.request_hash,
                    "committed",
                    &response_json,
                    input.now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok(outcome)
            }

            /// Re-admit a due `deferred_quota` / `deferred_capacity` run ONLY after
            /// reacquiring shared capacity locks and verifying limits + live state.
            /// Always preserves the original `defer_expires_at_ms`.
            #[allow(clippy::too_many_lines)]
            pub(in crate::store::automations) async fn re_admit_deferred_automation_run(
                &self,
                run_id: &str,
                limits: AdmissionLimits,
                next_backoff_ms: i64,
                now_ms: i64,
            ) -> Result<Option<AutomationRunRecord>> {
                let Some((automation_id, account_id)) = sql::query_as::<_, (String, String)>(
                    "SELECT automation_id, provider_account_id FROM automation_runs WHERE id = $1",
                )
                .bind(run_id)
                .fetch_optional(&self.pool)
                .await?
                else {
                    return Ok(None);
                };

                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::re_admit_deferred_automation_run").await?;
                Self::lock_capacity_rows_tx(&mut tx, &account_id, &automation_id, now_ms).await?;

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
                let Some(run_row) = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(run_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let run = run_row.decode()?;
                self.verify_run_tx(&mut tx, run_id).await?;
                if !matches!(
                    run.state,
                    RunState::DeferredQuota | RunState::DeferredCapacity
                ) {
                    sql::commit(tx).await?;
                    return Ok(None);
                }
                if run.defer_expires_at_ms.is_some_and(|exp| exp <= now_ms) {
                    sql::commit(tx).await?;
                    return Ok(None);
                }
                if automation.circuit_open_latched
                    || automation.pause_epoch != run.pause_epoch
                    || matches!(
                        automation.state,
                        AutomationState::Archived | AutomationState::CircuitOpen
                    )
                    || (run.trigger_source != TriggerSource::Manual
                        && automation.state != AutomationState::Active)
                {
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'cancelled', error_code = 'automation_state_changed', \
                             finished_at_ms = $1, updated_at_ms = {}(updated_at_ms + 1, $1) \
                         WHERE id = $2",
                        $max_fn
                    ))
                    .bind(now_ms)
                    .bind(run_id)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                if let Some(reason) =
                    Self::check_capacity_tx(&mut tx, &run.provider_account_id, Some(run_id), limits)
                        .await?
                {
                    let next_due = now_ms.saturating_add(next_backoff_ms.max(60_000));
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'deferred_capacity', deferred_until_ms = $1, \
                             defer_attempts = defer_attempts + 1, defer_reason = $2, \
                             updated_at_ms = {}(updated_at_ms + 1, $3) \
                         WHERE id = $4",
                        $max_fn
                    ))
                    .bind(next_due)
                    .bind(reason)
                    .bind(now_ms)
                    .bind(run_id)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                let upd = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'admitted', deferred_until_ms = NULL, defer_reason = NULL, \
                         started_at_ms = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $2 AND state IN ('deferred_quota', 'deferred_capacity')",
                    $max_fn
                ))
                .bind(now_ms)
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
                ensure!(upd.rows_affected() <= 1, "expected at most one updated run");
                let updated = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(run_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                sql::commit(tx).await?;
                Ok((upd.rows_affected() == 1).then_some(updated))
            }

            /// Atomically claim a durable `admitted` run (including promoted `queue_one`
            /// follow-ups or post-restart admitted runs) under capacity locks before dispatch.
            /// Re-checks live capacity limits and demotes to `deferred_capacity` if full.
            #[allow(clippy::too_many_lines)]
            pub(in crate::store::automations) async fn claim_admitted_run_for_dispatch(
                &self,
                run_id: &str,
                target_state: RunState,
                limits: AdmissionLimits,
                now_ms: i64,
            ) -> Result<Option<AutomationRunRecord>> {
                ensure!(
                    matches!(
                        target_state,
                        RunState::PreflightRunning | RunState::SessionStarting
                    ),
                    "invalid dispatch target state"
                );
                let Some((automation_id, account_id)) = sql::query_as::<_, (String, String)>(
                    "SELECT automation_id, provider_account_id FROM automation_runs WHERE id = $1",
                )
                .bind(run_id)
                .fetch_optional(&self.pool)
                .await?
                else {
                    return Ok(None);
                };

                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::claim_admitted_run_for_dispatch").await?;
                Self::lock_capacity_rows_tx(&mut tx, &account_id, &automation_id, now_ms).await?;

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
                let Some(run_row) = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(run_id)
                    .fetch_optional(&mut *tx)
                    .await?
                else {
                    sql::commit(tx).await?;
                    return Ok(None);
                };
                let run = run_row.decode()?;
                self.verify_run_tx(&mut tx, run_id).await?;
                if run.state != RunState::Admitted {
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                if automation.circuit_open_latched
                    || automation.pause_epoch != run.pause_epoch
                    || automation.state != AutomationState::Active
                {
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'cancelled', error_code = 'automation_state_changed', \
                             finished_at_ms = $1, updated_at_ms = {}(updated_at_ms + 1, $1) \
                         WHERE id = $2 AND state = 'admitted'",
                        $max_fn
                    ))
                    .bind(now_ms)
                    .bind(run_id)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                let pending_fences: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM automation_machine_fences f \
                     JOIN automation_runs r ON r.id = f.run_id \
                     WHERE r.automation_id = $1 AND f.machine_id = $2 AND f.state = 'pending'",
                )
                .bind(&automation_id)
                .bind(&run.execution_machine_id)
                .fetch_one(&mut *tx)
                .await?;
                let defer_reason = if pending_fences > 0 {
                    Some("pending_stop_fence")
                } else {
                    Self::check_capacity_tx(&mut tx, &run.provider_account_id, Some(run_id), limits)
                        .await?
                };
                if let Some(reason) = defer_reason {
                    let defer_until = now_ms.saturating_add(CAPACITY_DEFER_INITIAL_BACKOFF_MS);
                    let default_exp = now_ms.saturating_add(CAPACITY_DEFER_WINDOW_MS);
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'deferred_capacity', deferred_until_ms = $1, \
                             defer_expires_at_ms = COALESCE(defer_expires_at_ms, $2), \
                             defer_attempts = defer_attempts + 1, defer_reason = $3, \
                             started_at_ms = NULL, \
                             updated_at_ms = {}(updated_at_ms + 1, $4) \
                         WHERE id = $5 AND state = 'admitted'",
                        $max_fn
                    ))
                    .bind(defer_until)
                    .bind(default_exp)
                    .bind(reason)
                    .bind(now_ms)
                    .bind(run_id)
                    .execute(&mut *tx)
                    .await?;
                    sql::commit(tx).await?;
                    return Ok(None);
                }

                let upd = sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = $1, started_at_ms = $2, base_state_version = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $4 AND state = 'admitted'",
                    $max_fn
                ))
                .bind(target_state.as_str())
                .bind(now_ms)
                .bind(automation.state_version)
                .bind(run_id)
                .execute(&mut *tx)
                .await?;
                let claimed = sql::query_as::<_, RunRow>(&run_sql)
                    .bind(run_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                sql::commit(tx).await?;
                Ok((upd.rows_affected() == 1).then_some(claimed))
            }
        }
    };
}

automation_admission_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "GREATEST",
    " FOR UPDATE"
);
automation_admission_impl!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE", "MAX", "");
