//! PostgreSQL and SQLite query implementations for Automation definitions,
//! immutable revision staging, single-use action-bound approval challenges,
//! pause fencing, and receipt lookups (`docs/automations.md` §5).

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result, bail, ensure};
use sqlx::Row as _;

use super::types::{
    AdvanceScheduleNeutralInput, ApprovalChallengeRecord, ApprovalStatus, AutomationRecord,
    AutomationRevisionRecord, AutomationState, CallerMachinePlacement, ChallengeAction,
    ChallengeKind, ConsumeChallengeInput, CreateChallengeInput, OperationReceiptRecord,
    StageRevisionInput, StageRevisionResult,
};
use crate::store::{PostgresStorage, SqliteStorage};

pub(super) const AUTOMATION_COLS: &str = "id, owner_user_id, slug, title, description, state, \
    circuit_open_latched, active_revision_id, pending_revision_id, last_run_id, pause_epoch, \
    schedule_anchor_ms, last_scheduled_slot_ms, next_slot_at_ms, next_due_at_ms, \
    consecutive_failures, last_manual_run_at_ms, state_version, state_digest, created_at_ms, \
    updated_at_ms, archived_at_ms";

pub(super) const REVISION_COLS: &str = "id, automation_id, owner_user_id, revision_seq, \
    approval_status, definition_digest, bundle_definition_digest, context_tree_digest, \
    bundle_bytes, canonical_config_json, prompt_text, context_files_json, pinned_files_json, \
    execution_machine_id, execution_machine_fingerprint, runtime_machine_id, \
    runtime_machine_fingerprint, workspace_id, workspace_canonical_path, pinned_runtime_id, \
    pinned_exec_sha256, execution_profile, provider_id, provider_account_id, \
    staged_by_session_id, approved_by_user_id, approved_at_ms, rejected_by_user_id, \
    rejected_at_ms, created_at_ms";

const CHALLENGE_COLS: &str = "challenge_id, automation_id, owner_user_id, kind, action, \
    revision_id, expected_definition_digest, expected_context_tree_digest, expected_pause_epoch, \
    expected_state, operation_id, browser_session_id, state, expires_at_ms, consumed_at_ms, \
    created_at_ms";

#[derive(sqlx::FromRow)]
pub(super) struct AutomationRow {
    id: String,
    owner_user_id: String,
    slug: String,
    title: String,
    description: String,
    state: String,
    circuit_open_latched: bool,
    active_revision_id: Option<String>,
    pending_revision_id: Option<String>,
    last_run_id: Option<String>,
    pause_epoch: i64,
    schedule_anchor_ms: Option<i64>,
    last_scheduled_slot_ms: Option<i64>,
    next_slot_at_ms: Option<i64>,
    next_due_at_ms: Option<i64>,
    consecutive_failures: i64,
    last_manual_run_at_ms: Option<i64>,
    state_version: i64,
    state_digest: String,
    created_at_ms: i64,
    updated_at_ms: i64,
    archived_at_ms: Option<i64>,
}

impl AutomationRow {
    pub(super) fn decode(self) -> Result<AutomationRecord> {
        Ok(AutomationRecord {
            id: self.id,
            owner_user_id: self.owner_user_id,
            slug: self.slug,
            title: self.title,
            description: self.description,
            state: AutomationState::parse(&self.state)?,
            circuit_open_latched: self.circuit_open_latched,
            active_revision_id: self.active_revision_id,
            pending_revision_id: self.pending_revision_id,
            last_run_id: self.last_run_id,
            pause_epoch: self.pause_epoch,
            schedule_anchor_ms: self.schedule_anchor_ms,
            last_scheduled_slot_ms: self.last_scheduled_slot_ms,
            next_slot_at_ms: self.next_slot_at_ms,
            next_due_at_ms: self.next_due_at_ms,
            consecutive_failures: self.consecutive_failures,
            last_manual_run_at_ms: self.last_manual_run_at_ms,
            state_version: self.state_version,
            state_digest: self.state_digest,
            created_at_ms: self.created_at_ms,
            updated_at_ms: self.updated_at_ms,
            archived_at_ms: self.archived_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
pub(super) struct RevisionRow {
    id: String,
    automation_id: String,
    owner_user_id: String,
    revision_seq: i64,
    approval_status: String,
    definition_digest: String,
    bundle_definition_digest: String,
    context_tree_digest: String,
    bundle_bytes: i64,
    canonical_config_json: String,
    prompt_text: String,
    context_files_json: String,
    pinned_files_json: String,
    execution_machine_id: String,
    execution_machine_fingerprint: String,
    runtime_machine_id: String,
    runtime_machine_fingerprint: String,
    workspace_id: String,
    workspace_canonical_path: String,
    pinned_runtime_id: Option<String>,
    pinned_exec_sha256: Option<String>,
    execution_profile: String,
    provider_id: String,
    provider_account_id: Option<String>,
    staged_by_session_id: Option<String>,
    approved_by_user_id: Option<String>,
    approved_at_ms: Option<i64>,
    rejected_by_user_id: Option<String>,
    rejected_at_ms: Option<i64>,
    created_at_ms: i64,
}

impl RevisionRow {
    pub(super) fn decode(self) -> Result<AutomationRevisionRecord> {
        Ok(AutomationRevisionRecord {
            id: self.id,
            automation_id: self.automation_id,
            owner_user_id: self.owner_user_id,
            revision_seq: self.revision_seq,
            approval_status: ApprovalStatus::parse(&self.approval_status)?,
            definition_digest: self.definition_digest,
            bundle_definition_digest: self.bundle_definition_digest,
            context_tree_digest: self.context_tree_digest,
            bundle_bytes: self.bundle_bytes,
            canonical_config_json: self.canonical_config_json,
            prompt_text: self.prompt_text,
            context_files_json: self.context_files_json,
            pinned_files_json: self.pinned_files_json,
            execution_machine_id: self.execution_machine_id,
            execution_machine_fingerprint: self.execution_machine_fingerprint,
            runtime_machine_id: self.runtime_machine_id,
            runtime_machine_fingerprint: self.runtime_machine_fingerprint,
            workspace_id: self.workspace_id,
            workspace_canonical_path: self.workspace_canonical_path,
            pinned_runtime_id: self.pinned_runtime_id,
            pinned_exec_sha256: self.pinned_exec_sha256,
            execution_profile: self.execution_profile,
            provider_id: self.provider_id,
            provider_account_id: self.provider_account_id,
            staged_by_session_id: self.staged_by_session_id,
            approved_by_user_id: self.approved_by_user_id,
            approved_at_ms: self.approved_at_ms,
            rejected_by_user_id: self.rejected_by_user_id,
            rejected_at_ms: self.rejected_at_ms,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ChallengeRow {
    challenge_id: String,
    automation_id: String,
    owner_user_id: String,
    kind: String,
    action: String,
    revision_id: Option<String>,
    expected_definition_digest: Option<String>,
    expected_context_tree_digest: Option<String>,
    expected_pause_epoch: i64,
    expected_state: String,
    operation_id: String,
    browser_session_id: Option<String>,
    state: String,
    expires_at_ms: i64,
    consumed_at_ms: Option<i64>,
    created_at_ms: i64,
}

impl ChallengeRow {
    fn decode(self) -> Result<ApprovalChallengeRecord> {
        Ok(ApprovalChallengeRecord {
            challenge_id: self.challenge_id,
            automation_id: self.automation_id,
            owner_user_id: self.owner_user_id,
            kind: ChallengeKind::parse(&self.kind)?,
            action: ChallengeAction::parse(&self.action)?,
            revision_id: self.revision_id,
            expected_definition_digest: self.expected_definition_digest,
            expected_context_tree_digest: self.expected_context_tree_digest,
            expected_pause_epoch: self.expected_pause_epoch,
            expected_state: self.expected_state,
            operation_id: self.operation_id,
            browser_session_id: self.browser_session_id,
            state: self.state,
            expires_at_ms: self.expires_at_ms,
            consumed_at_ms: self.consumed_at_ms,
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(sqlx::FromRow)]
struct ReceiptRow {
    owner_user_id: String,
    operation_id: String,
    action: String,
    request_hash: String,
    status: String,
    response_json: String,
    created_at_ms: i64,
}

impl ReceiptRow {
    fn decode(self) -> OperationReceiptRecord {
        OperationReceiptRecord {
            owner_user_id: self.owner_user_id,
            operation_id: self.operation_id,
            action: self.action,
            request_hash: self.request_hash,
            status: self.status,
            response_json: self.response_json,
            created_at_ms: self.created_at_ms,
        }
    }
}

pub(super) fn persisted_revision_bytes(input: &StageRevisionInput) -> i64 {
    let total = input
        .canonical_config_json
        .len()
        .saturating_add(input.prompt_text.len())
        .saturating_add(input.context_files_json.len())
        .saturating_add(input.pinned_files_json.len())
        .saturating_add(input.request_hash.len())
        .saturating_add(512);
    i64::try_from(total)
        .unwrap_or(i64::MAX)
        .max(input.bundle_bytes)
}

use super::stage_validation::validate_stage_nul_fields;

fn enforce_caller_placement_match(
    caller: &CallerMachinePlacement,
    execution_machine_id: &str,
    runtime_machine_id: &str,
) -> Result<()> {
    ensure!(
        caller.execution_machine_id == execution_machine_id
            && caller.runtime_machine_id == runtime_machine_id,
        "cross_machine_denied: caller placement ({}/{}) does not match target ({execution_machine_id}/{runtime_machine_id})",
        caller.execution_machine_id,
        caller.runtime_machine_id
    );
    Ok(())
}

macro_rules! automation_queries_impl {
    ($storage:ty, $db:ty, $begin:literal, $max_fn:literal, $for_update:literal) => {
        impl $storage {
            pub(super) async fn lock_key_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                key: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO automation_capacity_locks (lock_key, updated_at_ms) \
                     VALUES ($1, $2) ON CONFLICT (lock_key) DO NOTHING",
                )
                .bind(key)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                let sql = format!(
                    "SELECT lock_key FROM automation_capacity_locks WHERE lock_key = $1{}",
                    $for_update
                );
                let _ = sql::query(&sql).bind(key).fetch_one(&mut **tx).await?;
                Ok(())
            }

            pub(super) async fn list_automations(
                &self,
                owner_user_id: &str,
                include_archived: bool,
            ) -> Result<Vec<AutomationRecord>> {
                let sql = if include_archived {
                    format!(
                        "SELECT {AUTOMATION_COLS} FROM automations \
                         WHERE owner_user_id = $1 ORDER BY updated_at_ms DESC"
                    )
                } else {
                    format!(
                        "SELECT {AUTOMATION_COLS} FROM automations \
                         WHERE owner_user_id = $1 AND state <> 'archived' \
                         ORDER BY updated_at_ms DESC"
                    )
                };
                let rows = sql::query_as::<_, AutomationRow>(&sql)
                    .bind(owner_user_id)
                    .fetch_all(&self.pool)
                    .await
                    .context("SELECT automations")?;
                rows.into_iter().map(AutomationRow::decode).collect()
            }

            pub(super) async fn get_automation(
                &self,
                owner_user_id: &str,
                id_or_slug: &str,
            ) -> Result<Option<AutomationRecord>> {
                let sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations \
                     WHERE owner_user_id = $1 \
                       AND (id = $2 OR (slug = $2 AND state <> 'archived')) \
                     ORDER BY CASE WHEN id = $2 THEN 0 ELSE 1 END \
                     LIMIT 1"
                );
                let row = sql::query_as::<_, AutomationRow>(&sql)
                    .bind(owner_user_id)
                    .bind(id_or_slug)
                    .fetch_optional(&self.pool)
                    .await
                    .context("SELECT automation by id or slug")?;
                row.map(AutomationRow::decode).transpose()
            }

            pub(super) async fn get_automation_by_id(
                &self,
                automation_id: &str,
            ) -> Result<Option<AutomationRecord>> {
                let sql = format!("SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1");
                let row = sql::query_as::<_, AutomationRow>(&sql)
                    .bind(automation_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(AutomationRow::decode).transpose()
            }

            pub(super) async fn list_automation_revisions(
                &self,
                automation_id: &str,
                limit: i64,
            ) -> Result<Vec<AutomationRevisionRecord>> {
                let sql = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions \
                     WHERE automation_id = $1 ORDER BY revision_seq DESC LIMIT $2"
                );
                let rows = sql::query_as::<_, RevisionRow>(&sql)
                    .bind(automation_id)
                    .bind(limit.clamp(1, 200))
                    .fetch_all(&self.pool)
                    .await?;
                rows.into_iter().map(RevisionRow::decode).collect()
            }

            pub(super) async fn get_automation_revision(
                &self,
                revision_id: &str,
            ) -> Result<Option<AutomationRevisionRecord>> {
                let sql = format!("SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1");
                let row = sql::query_as::<_, RevisionRow>(&sql)
                    .bind(revision_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(RevisionRow::decode).transpose()
            }

            pub(super) async fn get_automation_operation_receipt(
                &self,
                owner_user_id: &str,
                operation_id: &str,
            ) -> Result<Option<OperationReceiptRecord>> {
                let row = sql::query_as::<_, ReceiptRow>(
                    "SELECT owner_user_id, operation_id, action, request_hash, status, \
                            response_json, created_at_ms \
                     FROM automation_operation_receipts \
                     WHERE owner_user_id = $1 AND operation_id = $2",
                )
                .bind(owner_user_id)
                .bind(operation_id)
                .fetch_optional(&self.pool)
                .await?;
                Ok(row.map(ReceiptRow::decode))
            }

            pub(super) async fn stage_automation_revision(
                &self,
                input: &StageRevisionInput,
                agent: Option<(&str, i64)>,
            ) -> Result<StageRevisionResult> {
                if let Some(caller) = &input.caller_placement {
                    enforce_caller_placement_match(
                        caller,
                        &input.execution_machine_id,
                        &input.runtime_machine_id,
                    )?;
                }
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::stage_automation_revision").await?;
                let result=self.stage_revision_tx(&mut tx,input,agent,None).await?;
                sql::commit(tx).await?;
                Ok(result)
            }

            #[allow(clippy::too_many_lines)]
            pub(super) async fn stage_revision_tx(
                &self, tx:&mut sqlx::Transaction<'_,$db>,input:&StageRevisionInput,
                agent:Option<(&str,i64)>,expected_head:Option<&str>,
            )->Result<StageRevisionResult>{
                validate_stage_nul_fields(input)?;
                // Serialize all owner-wide staging counts and byte budgets before inspecting rows.
                let owner_lock = format!("owner:stage:{}", input.owner_user_id);
                Self::lock_key_tx(tx, &owner_lock, input.now_ms).await?;

                if let Some(receipt) = Self::check_receipt_tx(
                    tx,
                    &input.owner_user_id,
                    &input.operation_id,
                    &input.request_hash,
                )
                .await?
                {
                    let mut parsed: StageRevisionResult =
                        serde_json::from_str(&receipt.response_json)
                            .context("decoding replayed stage receipt")?;
                    parsed.replayed = true;
                    return Ok(parsed);
                }

                let existing = Self::find_or_create_automation_tx(tx, input).await?;
                if let Some(head) = expected_head {
                    ensure!(existing.pending_revision_id.as_deref().or(existing.active_revision_id.as_deref())==Some(head),"agent_conflict");
                }
                if let Some(caller) = &input.caller_placement {
                    if let Some(active_rev_id) = existing
                        .active_revision_id
                        .as_deref()
                        .or(existing.pending_revision_id.as_deref())
                    {
                        let rev_sql = format!(
                            "SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1"
                        );
                        if let Some(rev) = sql::query_as::<_, RevisionRow>(&rev_sql)
                            .bind(active_rev_id)
                            .fetch_optional(&mut **tx)
                            .await?
                        {
                            let rev = rev.decode()?;
                            enforce_caller_placement_match(
                                caller,
                                &rev.execution_machine_id,
                                &rev.runtime_machine_id,
                            )?;
                        }
                    }
                }
                let revision_id = crate::model::short_id::mint_m("arev");
                let snapshot = if let Some((id,source))=agent {
                    Some(self.project_snapshot_tx(tx,input,&existing.id,&revision_id,id,source).await?)
                } else {None};
                let snapshot_bytes = snapshot.as_ref().map_or(0, |s| {
                    i64::try_from(s.payload.len()).unwrap_or(i64::MAX)
                });
                let stored_bytes = persisted_revision_bytes(input).saturating_add(snapshot_bytes);
                let mut bound;
                let input = if let Some(s) = &snapshot {
                    bound = input.clone();
                    bound.definition_digest.clone_from(&s.definition);
                    &bound
                } else {
                    input
                };
                Self::enforce_revision_quotas_tx(tx, &existing.id, input, stored_bytes)
                    .await?;

                let next_seq: i64 = sql::query_scalar(
                    "SELECT COALESCE(MAX(revision_seq), 0) + 1 \
                     FROM automation_revisions WHERE automation_id = $1",
                )
                .bind(&existing.id)
                .fetch_one(&mut **tx)
                .await?;

                Self::insert_revision_tx(
                    tx,
                    &revision_id,
                    &existing.id,
                    next_seq,
                    input,
                    stored_bytes,
                )
                .await?;

                if let Some(snapshot) = snapshot {
                    self.insert_snapshot_tx(tx, &revision_id, &input.owner_user_id, &snapshot).await?;
                }
                let updated = sql::query(&format!(
                    "UPDATE automations \
                     SET title = $1, description = $2, pending_revision_id = $3, \
                         updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE id = $5 AND state <> 'archived'",
                    $max_fn
                ))
                .bind(&input.title)
                .bind(&input.description)
                .bind(&revision_id)
                .bind(input.now_ms)
                .bind(&existing.id)
                .execute(&mut **tx)
                .await?;
                ensure!(updated.rows_affected() == 1, "automation_archived");

                let auto_sql =
                    format!("SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1");
                let automation = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&existing.id)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;
                let rev_sql = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1"
                );
                let revision = sql::query_as::<_, RevisionRow>(&rev_sql)
                    .bind(&revision_id)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()?;

                let result = StageRevisionResult {
                    automation,
                    revision,
                    replayed: false,
                };
                let response_json = serde_json::to_string(&result)?;
                Self::write_receipt_tx(
                    tx,
                    &input.owner_user_id,
                    &input.operation_id,
                    "stage",
                    &input.request_hash,
                    "committed",
                    &response_json,
                    input.now_ms,
                )
                .await?;
                Ok(result)
            }

            async fn find_or_create_automation_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                input: &StageRevisionInput,
            ) -> Result<AutomationRecord> {
                let lookup_sql = match &input.existing_automation_id {
                    Some(_) => format!(
                        "SELECT {AUTOMATION_COLS} FROM automations \
                         WHERE owner_user_id = $1 AND id = $2{}",
                        $for_update
                    ),
                    None => format!(
                        "SELECT {AUTOMATION_COLS} FROM automations \
                         WHERE owner_user_id = $1 AND slug = $2 AND state <> 'archived'{}",
                        $for_update
                    ),
                };
                let key = input
                    .existing_automation_id
                    .as_deref()
                    .unwrap_or(&input.slug);
                if let Some(row) = sql::query_as::<_, AutomationRow>(&lookup_sql)
                    .bind(&input.owner_user_id)
                    .bind(key)
                    .fetch_optional(&mut **tx)
                    .await?
                {
                    let record = row.decode()?;
                    ensure!(
                        record.state != AutomationState::Archived,
                        "automation_archived: cannot stage new revisions onto archived automation"
                    );
                    return Ok(record);
                }
                if input.existing_automation_id.is_some() {
                    bail!("automation_not_found");
                }
                let active_count: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM automations \
                     WHERE owner_user_id = $1 AND state <> 'archived'",
                )
                .bind(&input.owner_user_id)
                .fetch_one(&mut **tx)
                .await?;
                ensure!(
                    active_count < input.max_automations_per_owner,
                    "quota_exceeded: owner already has {active_count} automations (limit {})",
                    input.max_automations_per_owner
                );
                let id = crate::model::short_id::mint_s("auto");
                sql::query(
                    "INSERT INTO automations ( \
                        id, owner_user_id, slug, title, description, state, \
                        created_at_ms, updated_at_ms \
                     ) VALUES ($1, $2, $3, $4, $5, 'pending_approval', $6, $6)",
                )
                .bind(&id)
                .bind(&input.owner_user_id)
                .bind(&input.slug)
                .bind(&input.title)
                .bind(&input.description)
                .bind(input.now_ms)
                .execute(&mut **tx)
                .await?;
                let sql = format!("SELECT {AUTOMATION_COLS} FROM automations WHERE id = $1");
                sql::query_as::<_, AutomationRow>(&sql)
                    .bind(&id)
                    .fetch_one(&mut **tx)
                    .await?
                    .decode()
            }

            async fn enforce_revision_quotas_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation_id: &str,
                input: &StageRevisionInput,
                stored_bytes: i64,
            ) -> Result<()> {
                let pending_count: i64 = sql::query_scalar(
                    "SELECT COUNT(*) FROM automation_revisions \
                     WHERE automation_id = $1 AND approval_status = 'pending'",
                )
                .bind(automation_id)
                .fetch_one(&mut **tx)
                .await?;
                ensure!(
                    pending_count < input.max_pending_revisions_per_automation,
                    "quota_exceeded: automation already has {pending_count} pending revisions (limit {})",
                    input.max_pending_revisions_per_automation
                );
                let mut owner_bytes: i64 = sql::query_scalar(
                    "SELECT CAST(COALESCE(SUM(bundle_bytes), 0) AS BIGINT) \
                     FROM automation_revisions WHERE owner_user_id = $1",
                )
                .bind(&input.owner_user_id)
                .fetch_one(&mut **tx)
                .await?;

                if owner_bytes.saturating_add(stored_bytes) > input.max_owner_bytes {
                    // Prune oldest unreferenced rejected/superseded revisions while
                    // strictly preserving active, pending, approved, and run-pinned revisions.
                    let prunable: Vec<(String, i64)> = sql::query_as(
                        "SELECT r.id, r.bundle_bytes \
                         FROM automation_revisions r \
                         JOIN automations a ON a.id = r.automation_id \
                         WHERE r.owner_user_id = $1 \
                           AND r.approval_status IN ('rejected', 'superseded') \
                           AND COALESCE(a.active_revision_id, '') <> r.id \
                           AND COALESCE(a.pending_revision_id, '') <> r.id \
                           AND NOT EXISTS ( \
                               SELECT 1 FROM automation_runs run WHERE run.revision_id = r.id \
                           ) \
                         ORDER BY r.created_at_ms ASC LIMIT 64",
                    )
                    .bind(&input.owner_user_id)
                    .fetch_all(&mut **tx)
                    .await?;
                    for (rev_id, bytes) in prunable {
                        if owner_bytes.saturating_add(stored_bytes) <= input.max_owner_bytes {
                            break;
                        }
                        let del = sql::query("DELETE FROM automation_revisions WHERE id = $1")
                            .bind(&rev_id)
                            .execute(&mut **tx)
                            .await?;
                        if del.rows_affected() == 1 {
                            owner_bytes = owner_bytes.saturating_sub(bytes);
                        }
                    }
                }
                ensure!(
                    owner_bytes.saturating_add(stored_bytes) <= input.max_owner_bytes,
                    "quota_exceeded: owner staged revision bytes {} + {} exceeds limit {}",
                    owner_bytes,
                    stored_bytes,
                    input.max_owner_bytes
                );
                Ok(())
            }

            async fn insert_revision_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                revision_id: &str,
                automation_id: &str,
                revision_seq: i64,
                input: &StageRevisionInput,
                stored_bytes: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO automation_revisions ( \
                        id, automation_id, owner_user_id, revision_seq, approval_status, \
                        definition_digest, bundle_definition_digest, context_tree_digest, \
                        bundle_bytes, canonical_config_json, prompt_text, context_files_json, \
                        pinned_files_json, execution_machine_id, execution_machine_fingerprint, \
                        runtime_machine_id, runtime_machine_fingerprint, workspace_id, \
                        workspace_canonical_path, pinned_runtime_id, pinned_exec_sha256, \
                        execution_profile, provider_id, provider_account_id, \
                        staged_by_session_id, created_at_ms \
                     ) VALUES ( \
                        $1, $2, $3, $4, 'pending', $5, $6, $7, $8, $9, $10, $11, $12, \
                        $13, $14, $15, $16, $17, $18, $19, $20, $21, $22, $23, $24, $25 \
                     )",
                )
                .bind(revision_id)
                .bind(automation_id)
                .bind(&input.owner_user_id)
                .bind(revision_seq)
                .bind(&input.definition_digest)
                .bind(&input.bundle_definition_digest)
                .bind(&input.context_tree_digest)
                .bind(stored_bytes)
                .bind(&input.canonical_config_json)
                .bind(&input.prompt_text)
                .bind(&input.context_files_json)
                .bind(&input.pinned_files_json)
                .bind(&input.execution_machine_id)
                .bind(&input.execution_machine_fingerprint)
                .bind(&input.runtime_machine_id)
                .bind(&input.runtime_machine_fingerprint)
                .bind(&input.workspace_id)
                .bind(&input.workspace_canonical_path)
                .bind(&input.pinned_runtime_id)
                .bind(&input.pinned_exec_sha256)
                .bind(&input.execution_profile)
                .bind(&input.provider_id)
                .bind(&input.provider_account_id)
                .bind(&input.staged_by_session_id)
                .bind(input.now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            pub(super) async fn create_automation_approval_challenge(
                &self,
                input: &CreateChallengeInput,
            ) -> Result<ApprovalChallengeRecord> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "automations::create_challenge").await?;
                if matches!(
                    input.action,
                    ChallengeAction::Approve | ChallengeAction::ResumeCircuit
                ) {
                    let active: Option<String> = sql::query_scalar(&format!(
                        "SELECT active_revision_id FROM automations WHERE id=$1 AND owner_user_id=$2{}",
                        $for_update
                    ))
                    .bind(&input.automation_id)
                    .bind(&input.owner_user_id)
                    .fetch_one(&mut *tx)
                    .await?;
                    let selected = if input.action == ChallengeAction::Approve {
                        input.revision_id.as_ref()
                    } else {
                        active.as_ref()
                    };
                    if let Some(id) = selected {
                        let revision = self.verify_revision_tx(&mut tx, id).await?;
                        ensure!(
                            revision.automation_id == input.automation_id
                                && revision.owner_user_id == input.owner_user_id,
                            "challenge owner mismatch"
                        );
                        if revision.definition_digest.starts_with("v2:") {
                            ensure!(
                                input.expected_definition_digest.as_ref() == Some(&revision.definition_digest),
                                "revision_mismatch"
                            );
                        }
                    }
                }
                let challenge_id = crate::model::short_id::mint_m(match input.kind {
                    ChallengeKind::Intent => "aint",
                    ChallengeKind::Challenge => "achg",
                });
                sql::query(
                    "INSERT INTO automation_approval_challenges ( \
                        challenge_id, automation_id, owner_user_id, kind, action, revision_id, \
                        expected_definition_digest, expected_context_tree_digest, \
                        expected_pause_epoch, expected_state, operation_id, \
                        browser_session_id, token_sha256, state, expires_at_ms, created_at_ms \
                     ) VALUES ( \
                        $1, $2, $3, $4, $5, $6, $7, $8, $9, $10, $11, $12, $13, 'pending', $14, $15 \
                     )",
                )
                .bind(&challenge_id)
                .bind(&input.automation_id)
                .bind(&input.owner_user_id)
                .bind(input.kind.as_str())
                .bind(input.action.as_str())
                .bind(&input.revision_id)
                .bind(&input.expected_definition_digest)
                .bind(&input.expected_context_tree_digest)
                .bind(input.expected_pause_epoch)
                .bind(&input.expected_state)
                .bind(&input.operation_id)
                .bind(&input.browser_session_id)
                .bind(&input.token_sha256)
                .bind(input.expires_at_ms)
                .bind(input.now_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                let sql = format!(
                    "SELECT {CHALLENGE_COLS} FROM automation_approval_challenges \
                     WHERE challenge_id = $1"
                );
                sql::query_as::<_, ChallengeRow>(&sql)
                    .bind(&challenge_id)
                    .fetch_one(&self.pool)
                    .await?
                    .decode()
            }

            pub(super) async fn get_automation_approval_challenge(
                &self,
                challenge_id: &str,
            ) -> Result<Option<ApprovalChallengeRecord>> {
                let sql = format!(
                    "SELECT {CHALLENGE_COLS} FROM automation_approval_challenges \
                     WHERE challenge_id = $1"
                );
                let row = sql::query_as::<_, ChallengeRow>(&sql)
                    .bind(challenge_id)
                    .fetch_optional(&self.pool)
                    .await?;
                row.map(ChallengeRow::decode).transpose()
            }

            #[allow(clippy::too_many_lines)]
            pub(super) async fn consume_automation_approval_challenge(
                &self,
                input: &ConsumeChallengeInput,
            ) -> Result<AutomationRecord> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::consume_automation_approval_challenge").await?;
                // Uniform lock order: lock automations row FIRST using URL target + owner.
                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations \
                     WHERE id = $1 AND owner_user_id = $2{}",
                    $for_update
                );
                let automation = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&input.automation_id)
                    .bind(&input.owner_user_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("automation_not_found"))?
                    .decode()?;
                ensure!(
                    automation.state != AutomationState::Archived,
                    "automation_archived"
                );

                let sql = format!(
                    "SELECT {CHALLENGE_COLS}, token_sha256 FROM automation_approval_challenges \
                     WHERE challenge_id = $1{}",
                    $for_update
                );
                let row = sql::query(&sql)
                    .bind(&input.challenge_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("challenge_not_found"))?;
                let kind = ChallengeKind::parse(row.get::<String, _>("kind").as_str())?;
                let state: String = row.get("state");
                let owner: String = row.get("owner_user_id");
                let action_str: String = row.get("action");
                let token_hash: String = row.get("token_sha256");
                let expires_at: i64 = row.get("expires_at_ms");
                let challenge_auto_id: String = row.get("automation_id");
                let challenge_rev: Option<String> = row.get("revision_id");
                let challenge_def: Option<String> = row.get("expected_definition_digest");
                let challenge_tree: Option<String> = row.get("expected_context_tree_digest");
                let challenge_pause_epoch: i64 = row.get("expected_pause_epoch");
                let challenge_expected_state: String = row.get("expected_state");
                let challenge_op_id: String = row.get("operation_id");
                let challenge_browser_sid: Option<String> = row.get("browser_session_id");

                ensure!(
                    kind == ChallengeKind::Challenge,
                    "browser_approval_required: intent cannot be used as confirmation proof"
                );
                ensure!(
                    challenge_auto_id == input.automation_id,
                    "challenge_target_mismatch"
                );
                ensure!(owner == input.owner_user_id, "challenge_owner_mismatch");
                ensure!(
                    action_str == input.action.as_str(),
                    "challenge_action_mismatch"
                );
                ensure!(state == "pending", "challenge_already_used");
                ensure!(expires_at > input.now_ms, "challenge_expired");
                ensure!(token_hash == input.token_sha256, "challenge_token_invalid");
                ensure!(
                    challenge_browser_sid.as_deref() == Some(input.browser_session_id.as_str()),
                    "challenge_session_mismatch"
                );
                ensure!(
                    automation.pause_epoch == input.expected_pause_epoch
                        && automation.pause_epoch == challenge_pause_epoch,
                    "automation_state_changed: pause_epoch mismatch"
                );
                if !challenge_expected_state.is_empty() {
                    ensure!(
                        automation.state.as_str() == challenge_expected_state,
                        "automation_state_changed"
                    );
                }
                if !challenge_op_id.is_empty() {
                    ensure!(
                        challenge_op_id == input.operation_id,
                        "challenge_operation_mismatch"
                    );
                }

                if matches!(
                    input.action,
                    ChallengeAction::Approve | ChallengeAction::ResumeCircuit
                ) {
                    let selected = if input.action == ChallengeAction::Approve {
                        challenge_rev.as_ref()
                    } else {
                        automation.active_revision_id.as_ref()
                    };
                    if let Some(id) = selected {
                        let revision = self.verify_revision_tx(&mut tx, id).await?;
                        ensure!(
                            revision.automation_id == automation.id
                                && revision.owner_user_id == automation.owner_user_id,
                            "challenge owner mismatch"
                        );
                        if revision.definition_digest.starts_with("v2:") {
                            ensure!(
                                challenge_def.as_ref() == Some(&revision.definition_digest),
                                "revision_mismatch"
                            );
                        }
                    }
                }
                Self::apply_challenge_effect_tx(
                    &mut tx,
                    &automation,
                    input,
                    challenge_rev.as_deref(),
                    challenge_def.as_deref(),
                    challenge_tree.as_deref(),
                )
                .await?;

                let consumed = sql::query(
                    "UPDATE automation_approval_challenges \
                     SET state = 'consumed', consumed_at_ms = $1 \
                     WHERE challenge_id = $2 AND state = 'pending'",
                )
                .bind(input.now_ms)
                .bind(&input.challenge_id)
                .execute(&mut *tx)
                .await?;
                ensure!(consumed.rows_affected() == 1, "challenge_already_used");

                let updated = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(&automation.id)
                    .bind(&input.owner_user_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                sql::commit(tx).await?;
                Ok(updated)
            }

            async fn apply_challenge_effect_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                input: &ConsumeChallengeInput,
                challenge_rev: Option<&str>,
                challenge_def: Option<&str>,
                challenge_tree: Option<&str>,
            ) -> Result<()> {
                match input.action {
                    ChallengeAction::Approve => {
                        Self::approve_revision_tx(
                            tx,
                            automation,
                            input,
                            challenge_rev,
                            challenge_def,
                            challenge_tree,
                        )
                        .await?;
                    }
                    ChallengeAction::Reject => {
                        Self::reject_revision_tx(
                            tx,
                            automation,
                            input,
                            challenge_rev,
                            challenge_def,
                            challenge_tree,
                        )
                        .await?;
                    }
                    ChallengeAction::ResumeCircuit => {
                        ensure!(
                            matches!(
                                automation.state,
                                AutomationState::Paused | AutomationState::CircuitOpen
                            ) || automation.circuit_open_latched,
                            "automation_not_resumable"
                        );
                        ensure!(
                            automation.active_revision_id.is_some(),
                            "no_active_revision"
                        );
                        let res = sql::query(&format!(
                            "UPDATE automations \
                             SET state = 'active', circuit_open_latched = FALSE, \
                                 consecutive_failures = 0, \
                                 next_slot_at_ms = $1, next_due_at_ms = $2, \
                                 updated_at_ms = {}(updated_at_ms + 1, $3) \
                             WHERE id = $4 AND pause_epoch = $5 AND state <> 'archived'",
                            $max_fn
                        ))
                        .bind(input.next_slot_at_ms)
                        .bind(input.next_due_at_ms)
                        .bind(input.now_ms)
                        .bind(&automation.id)
                        .bind(automation.pause_epoch)
                        .execute(&mut **tx)
                        .await?;
                        ensure!(res.rows_affected() == 1, "automation_state_changed");
                    }
                    ChallengeAction::Archive => {
                        let res = sql::query(&format!(
                            "UPDATE automations \
                             SET state = 'archived', pause_epoch = pause_epoch + 1, \
                                 next_slot_at_ms = NULL, next_due_at_ms = NULL, \
                                 archived_at_ms = $1, \
                                 updated_at_ms = {}(updated_at_ms + 1, $1) \
                             WHERE id = $2 AND pause_epoch = $3 AND state <> 'archived'",
                            $max_fn
                        ))
                        .bind(input.now_ms)
                        .bind(&automation.id)
                        .bind(automation.pause_epoch)
                        .execute(&mut **tx)
                        .await?;
                        ensure!(res.rows_affected() == 1, "automation_state_changed");
                        Self::fence_or_cancel_runs_on_stop_tx(
                            tx,
                            &automation.id,
                            "automation_archived",
                            input.now_ms,
                        )
                        .await?;
                    }
                }
                Ok(())
            }

            async fn approve_revision_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                input: &ConsumeChallengeInput,
                challenge_rev: Option<&str>,
                challenge_def: Option<&str>,
                challenge_tree: Option<&str>,
            ) -> Result<()> {
                let rev_id = input
                    .expected_revision_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_revision_id"))?;
                ensure!(challenge_rev == Some(rev_id), "revision_mismatch");
                ensure!(
                    automation.pending_revision_id.as_deref() == Some(rev_id),
                    "pending_revision_changed"
                );
                let expected_def = input
                    .expected_definition_digest
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_definition_digest"))?;
                let expected_tree = input
                    .expected_context_tree_digest
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_context_tree_digest"))?;
                ensure!(challenge_def == Some(expected_def), "revision_digest_changed");
                ensure!(
                    challenge_tree == Some(expected_tree),
                    "revision_digest_changed"
                );

                let rev_sql = format!(
                    "SELECT {REVISION_COLS} FROM automation_revisions \
                     WHERE id = $1 AND automation_id = $2{}",
                    $for_update
                );
                let rev = sql::query_as::<_, RevisionRow>(&rev_sql)
                    .bind(rev_id)
                    .bind(&automation.id)
                    .fetch_optional(&mut **tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("revision_not_found"))?
                    .decode()?;
                ensure!(
                    rev.approval_status == ApprovalStatus::Pending,
                    "revision_not_pending"
                );
                ensure!(
                    rev.definition_digest == expected_def
                        && rev.context_tree_digest == expected_tree,
                    "revision_digest_changed"
                );

                sql::query(
                    "UPDATE automation_revisions \
                     SET approval_status = 'superseded' \
                     WHERE automation_id = $1 AND id <> $2 \
                       AND approval_status IN ('approved', 'pending')",
                )
                .bind(&automation.id)
                .bind(rev_id)
                .execute(&mut **tx)
                .await?;
                let rev_upd = sql::query(
                    "UPDATE automation_revisions \
                     SET approval_status = 'approved', approved_by_user_id = $1, \
                         approved_at_ms = $2 \
                     WHERE id = $3 AND approval_status = 'pending'",
                )
                .bind(&input.owner_user_id)
                .bind(input.now_ms)
                .bind(rev_id)
                .execute(&mut **tx)
                .await?;
                ensure!(rev_upd.rows_affected() == 1, "revision_not_pending");

                let auto_upd = sql::query(&format!(
                    "UPDATE automations \
                     SET state = 'active', circuit_open_latched = FALSE, \
                         active_revision_id = $1, pending_revision_id = NULL, \
                         consecutive_failures = 0, \
                         schedule_anchor_ms = COALESCE(schedule_anchor_ms, $2), \
                         next_slot_at_ms = $3, next_due_at_ms = $4, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $5 AND pause_epoch = $6 AND state <> 'archived' \
                       AND pending_revision_id = $1",
                    $max_fn
                ))
                .bind(rev_id)
                .bind(input.now_ms)
                .bind(input.next_slot_at_ms)
                .bind(input.next_due_at_ms)
                .bind(&automation.id)
                .bind(automation.pause_epoch)
                .execute(&mut **tx)
                .await?;
                ensure!(auto_upd.rows_affected() == 1, "automation_state_changed");
                Ok(())
            }

            async fn reject_revision_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation: &AutomationRecord,
                input: &ConsumeChallengeInput,
                challenge_rev: Option<&str>,
                challenge_def: Option<&str>,
                challenge_tree: Option<&str>,
            ) -> Result<()> {
                let rev_id = input
                    .expected_revision_id
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_revision_id"))?;
                ensure!(challenge_rev == Some(rev_id), "revision_mismatch");
                ensure!(
                    automation.pending_revision_id.as_deref() == Some(rev_id),
                    "pending_revision_changed"
                );
                let expected_def = input
                    .expected_definition_digest
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_definition_digest"))?;
                let expected_tree = input
                    .expected_context_tree_digest
                    .as_deref()
                    .ok_or_else(|| anyhow::anyhow!("missing_expected_context_tree_digest"))?;
                ensure!(challenge_def == Some(expected_def), "revision_digest_changed");
                ensure!(
                    challenge_tree == Some(expected_tree),
                    "revision_digest_changed"
                );

                let rev_upd = sql::query(
                    "UPDATE automation_revisions \
                     SET approval_status = 'rejected', rejected_by_user_id = $1, \
                         rejected_at_ms = $2 \
                     WHERE id = $3 AND automation_id = $4 AND approval_status = 'pending' \
                       AND definition_digest = $5 AND context_tree_digest = $6",
                )
                .bind(&input.owner_user_id)
                .bind(input.now_ms)
                .bind(rev_id)
                .bind(&automation.id)
                .bind(expected_def)
                .bind(expected_tree)
                .execute(&mut **tx)
                .await?;
                ensure!(rev_upd.rows_affected() == 1, "revision_not_pending");

                let auto_upd = sql::query(&format!(
                    "UPDATE automations \
                     SET pending_revision_id = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $1) \
                     WHERE id = $2 AND pause_epoch = $3 AND pending_revision_id = $4",
                    $max_fn
                ))
                .bind(input.now_ms)
                .bind(&automation.id)
                .bind(automation.pause_epoch)
                .bind(rev_id)
                .execute(&mut **tx)
                .await?;
                ensure!(auto_upd.rows_affected() == 1, "automation_state_changed");
                Ok(())
            }

            pub(super) async fn fence_or_cancel_runs_on_stop_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                automation_id: &str,
                reason: &str,
                now_ms: i64,
            ) -> Result<()> {
                // Cancel non-started queued/deferred/admitted runs immediately (no live worker).
                sql::query(&format!(
                    "UPDATE automation_runs \
                     SET state = 'cancelled', error_code = $1, \
                         finished_at_ms = $2, updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE automation_id = $3 \
                       AND state IN ('admitted', 'queued_followup', 'deferred_quota', 'deferred_capacity')",
                    $max_fn
                ))
                .bind(reason)
                .bind(now_ms)
                .bind(automation_id)
                .execute(&mut **tx)
                .await?;

                // Started runs retain their primary slot in `stopping` with a durable Machine stop fence.
                let live_runs: Vec<(String, String)> = sql::query_as(&format!(
                    "SELECT id, execution_machine_id FROM automation_runs \
                     WHERE automation_id = $1 \
                       AND state IN ('preflight_running', 'session_starting', 'running', 'awaiting_input') \
                     ORDER BY id ASC{}",
                    $for_update
                ))
                .bind(automation_id)
                .fetch_all(&mut **tx)
                .await?;
                for (run_id, machine_id) in live_runs {
                    sql::query(&format!(
                        "UPDATE automation_runs \
                         SET state = 'stopping', stop_requested_at_ms = COALESCE(stop_requested_at_ms, $1), \
                             stop_reason = COALESCE(stop_reason, $2), \
                             updated_at_ms = {}(updated_at_ms + 1, $1) \
                         WHERE id = $3",
                        $max_fn
                    ))
                    .bind(now_ms)
                    .bind(reason)
                    .bind(&run_id)
                    .execute(&mut **tx)
                    .await?;
                    sql::query(
                        "INSERT INTO automation_machine_fences ( \
                            run_id, machine_id, fence_kind, state, created_at_ms, updated_at_ms \
                         ) VALUES ($1, $2, 'stop_run', 'pending', $3, $3) \
                         ON CONFLICT (run_id) DO UPDATE SET \
                            fence_kind = 'stop_run', state = 'pending', updated_at_ms = EXCLUDED.updated_at_ms",
                    )
                    .bind(&run_id)
                    .bind(&machine_id)
                    .bind(now_ms)
                    .execute(&mut **tx)
                    .await?;
                }
                Ok(())
            }

            pub(super) async fn pause_automation(
                &self,
                owner_user_id: &str,
                automation_id: &str,
                caller_placement: Option<&CallerMachinePlacement>,
                operation_id: &str,
                request_hash: &str,
                now_ms: i64,
            ) -> Result<(AutomationRecord, bool)> {
                let mut tx = sql::labeled_begin(&self.pool, $begin, "automations::pause_automation").await?;
                if let Some(receipt) =
                    Self::check_receipt_tx(&mut tx, owner_user_id, operation_id, request_hash)
                        .await?
                {
                    let record: AutomationRecord = serde_json::from_str(&receipt.response_json)?;
                    sql::commit(tx).await?;
                    return Ok((record, true));
                }
                let auto_sql = format!(
                    "SELECT {AUTOMATION_COLS} FROM automations \
                     WHERE owner_user_id = $1 AND id = $2{}",
                    $for_update
                );
                let current = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(owner_user_id)
                    .bind(automation_id)
                    .fetch_optional(&mut *tx)
                    .await?
                    .ok_or_else(|| anyhow::anyhow!("automation_not_found"))?
                    .decode()?;
                ensure!(
                    current.state != AutomationState::Archived,
                    "automation_archived"
                );
                if let Some(caller) = caller_placement {
                    let rev_id = current
                        .active_revision_id
                        .as_deref()
                        .or(current.pending_revision_id.as_deref())
                        .ok_or_else(|| anyhow::anyhow!("cross_machine_denied"))?;
                    let rev_sql = format!(
                        "SELECT {REVISION_COLS} FROM automation_revisions WHERE id = $1"
                    );
                    let rev = sql::query_as::<_, RevisionRow>(&rev_sql)
                        .bind(rev_id)
                        .fetch_optional(&mut *tx)
                        .await?
                        .ok_or_else(|| anyhow::anyhow!("cross_machine_denied"))?
                        .decode()?;
                    enforce_caller_placement_match(
                        caller,
                        &rev.execution_machine_id,
                        &rev.runtime_machine_id,
                    )?;
                }
                // Preserve circuit_open_latched across Pause so Pause can never bypass
                // the browser-step-up circuit recovery gate.
                let next_latch =
                    current.circuit_open_latched || current.state == AutomationState::CircuitOpen;
                sql::query(&format!(
                    "UPDATE automations \
                     SET state = 'paused', circuit_open_latched = $1, \
                         pause_epoch = pause_epoch + 1, \
                         next_slot_at_ms = NULL, next_due_at_ms = NULL, \
                         updated_at_ms = {}(updated_at_ms + 1, $2) \
                     WHERE id = $3",
                    $max_fn
                ))
                .bind(next_latch)
                .bind(now_ms)
                .bind(automation_id)
                .execute(&mut *tx)
                .await?;
                Self::fence_or_cancel_runs_on_stop_tx(
                    &mut tx,
                    automation_id,
                    "automation_paused",
                    now_ms,
                )
                .await?;
                let updated = sql::query_as::<_, AutomationRow>(&auto_sql)
                    .bind(owner_user_id)
                    .bind(automation_id)
                    .fetch_one(&mut *tx)
                    .await?
                    .decode()?;
                let response_json = serde_json::to_string(&updated)?;
                Self::write_receipt_tx(
                    &mut tx,
                    owner_user_id,
                    operation_id,
                    "pause",
                    request_hash,
                    "committed",
                    &response_json,
                    now_ms,
                )
                .await?;
                sql::commit(tx).await?;
                Ok((updated, false))
            }

            pub(super) async fn advance_automation_schedule_neutral(
                &self,
                input: &AdvanceScheduleNeutralInput,
            ) -> Result<bool> {
                let mut tx =
                    sql::labeled_begin(&self.pool, $begin, "automations::advance_schedule").await?;
                self.verify_revision_tx(&mut tx, &input.expected_revision_id)
                    .await?;
                let res = sql::query(&format!(
                    "UPDATE automations \
                     SET last_scheduled_slot_ms = $1, next_slot_at_ms = $2, \
                         next_due_at_ms = $3, updated_at_ms = {}(updated_at_ms + 1, $4) \
                     WHERE id = $5 AND state = 'active' AND circuit_open_latched = FALSE \
                       AND active_revision_id = $6 AND pause_epoch = $7 \
                       AND next_slot_at_ms = $8 AND next_due_at_ms = $9",
                    $max_fn
                ))
                .bind(input.last_scheduled_slot_ms)
                .bind(input.next_slot_at_ms)
                .bind(input.next_due_at_ms)
                .bind(input.now_ms)
                .bind(&input.automation_id)
                .bind(&input.expected_revision_id)
                .bind(input.expected_pause_epoch)
                .bind(input.expected_next_slot_at_ms)
                .bind(input.expected_next_due_at_ms)
                .execute(&mut *tx)
                .await?;
                sql::commit(tx).await?;
                Ok(res.rows_affected() > 0)
            }

            pub(super) async fn check_receipt_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                owner_user_id: &str,
                operation_id: &str,
                request_hash: &str,
            ) -> Result<Option<OperationReceiptRecord>> {
                let row = sql::query_as::<_, ReceiptRow>(
                    "SELECT owner_user_id, operation_id, action, request_hash, status, \
                            response_json, created_at_ms \
                     FROM automation_operation_receipts \
                     WHERE owner_user_id = $1 AND operation_id = $2",
                )
                .bind(owner_user_id)
                .bind(operation_id)
                .fetch_optional(&mut **tx)
                .await?;
                let Some(row) = row else {
                    return Ok(None);
                };
                let rec = row.decode();
                ensure!(
                    rec.request_hash == request_hash,
                    "operation_id_conflict: operation `{operation_id}` was already used with different arguments"
                );
                Ok(Some(rec))
            }

            #[allow(clippy::too_many_arguments)]
            pub(super) async fn write_receipt_tx(
                tx: &mut sqlx::Transaction<'_, $db>,
                owner_user_id: &str,
                operation_id: &str,
                action: &str,
                request_hash: &str,
                status: &str,
                response_json: &str,
                now_ms: i64,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO automation_operation_receipts ( \
                        owner_user_id, operation_id, action, request_hash, status, \
                        response_json, created_at_ms \
                     ) VALUES ($1, $2, $3, $4, $5, $6, $7)",
                )
                .bind(owner_user_id)
                .bind(operation_id)
                .bind(action)
                .bind(request_hash)
                .bind(status)
                .bind(response_json)
                .bind(now_ms)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }
        }
    };
}

automation_queries_impl!(
    PostgresStorage,
    sqlx::Postgres,
    "BEGIN",
    "GREATEST",
    " FOR UPDATE"
);

automation_queries_impl!(SqliteStorage, sqlx::Sqlite, "BEGIN IMMEDIATE", "MAX", "");
