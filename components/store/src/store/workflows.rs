//! Durable persistence for Stage 4 Target-hosted `run_workflow`
//! (`workflows`, `workflow_events`, `workflow_agents`, `workflow_rpc_receipts`,
//! `workflow_notices`).

mod agent_queries;
pub mod ledger;
mod moved;
mod queries;
pub mod rules;
pub mod steps;
#[cfg(test)]
mod tests;
pub mod types;

use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

use super::transcripts::Find;
use super::{
    StorageBackend, Store,
    ledger_place::from_place,
    notices::{ledger::NoticeTables, reads as notices},
};
use ledger::{self as rows, WorkflowTables};
use rules::Gone;
use steps::Step;
pub use types::{
    AdmitWorkflow, AdmitWorkflowAgentOutcome, AdmitWorkflowAgentRun, AdmitWorkflowAgentTurn,
    AdmitWorkflowOutcome, CancelWorkflowRpcOutcome, MAX_ACTIVE_TURNS_PER_WORKFLOW,
    MAX_CONCURRENT_WORKFLOWS_PER_MACHINE, MAX_CONCURRENT_WORKFLOWS_PER_SESSION,
    MAX_RETAINED_HANDLES_PER_WORKFLOW, MAX_TOTAL_AGENTS_PER_WORKFLOW, MAX_TURNS_PER_WORKFLOW_AGENT,
    RecordWorkflowAgentFinish, RecordWorkflowAgentFinishOutcome, RecordWorkflowEvent,
    RecordWorkflowEventOutcome, RpcReserveOutcome, SYNC_WAIT_LEASE_MS, SettleWorkflowAgentTurnEnd,
    SettleWorkflowAgentTurnEndOutcome, SettleWorkflowTerminal, SettleWorkflowTerminalOutcome,
    WORKFLOW_ERROR_MAX_BYTES, WORKFLOW_EVENT_BODY_MAX_BYTES, WORKFLOW_FINISH_JSON_MAX_BYTES,
    WORKFLOW_NOTICE_TEXT_MAX_BYTES, WORKFLOW_OUTPUT_TAIL_MAX_BYTES,
    WORKFLOW_RPC_RESPONSE_MAX_BYTES, WorkflowAgentCleanupOutcome, WorkflowAgentCloseOutcome,
    WorkflowAgentRecord, WorkflowAgentState, WorkflowAgentWorkspaceMode, WorkflowCleanupState,
    WorkflowEventKind, WorkflowEventRecord, WorkflowHandoffState, WorkflowNoticeRecord,
    WorkflowRecord, WorkflowRpcKind, WorkflowRpcReceiptRecord, WorkflowRpcState, WorkflowState,
    completion_id_for_workflow,
};

/// Fast DB-only Clear under `order_session_clear` (PostgreSQL).
/// Never acquires advisory locks; follows strict row lock order
/// `workflows -> workflow_agents -> workflow_notices`.
pub(in crate::store) async fn clear_on_transcript_clear_pg(
    tx: &mut sqlx::Transaction<'_, sqlx::Postgres>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE workflows \
         SET clear_generation = clear_generation + 1, \
             sync_wait_reserved = FALSE, \
             sync_wait_owner = NULL, \
             sync_wait_lease_until_ms = NULL, \
             handoff_state = CASE WHEN handoff_state = 'pending' THEN 'suppressed' ELSE handoff_state END, \
             state = CASE WHEN state IN ('starting', 'running') THEN 'cancelling' ELSE state END, \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_agents \
         SET state = 'stopping', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 \
           AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state IN ('enqueued', 'pending_sync')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = GREATEST(updated_at_ms + 1, $2) \
         WHERE parent_session_id = $1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

/// Fast DB-only Clear under `order_session_clear` (SQLite).
pub(in crate::store) async fn clear_on_transcript_clear_sqlite(
    tx: &mut sqlx::Transaction<'_, sqlx::Sqlite>,
    session_id: &str,
    now_ms: i64,
) -> Result<()> {
    sql::query(
        "UPDATE workflows \
         SET clear_generation = clear_generation + 1, \
             sync_wait_reserved = 0, \
             sync_wait_owner = NULL, \
             sync_wait_lease_until_ms = NULL, \
             handoff_state = CASE WHEN handoff_state = 'pending' THEN 'suppressed' ELSE handoff_state END, \
             state = CASE WHEN state IN ('starting', 'running') THEN 'cancelling' ELSE state END, \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_agents \
         SET state = 'stopping', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 \
           AND NOT (state IN ('killed', 'failed') AND cleanup_state = 'confirmed')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_notices \
         SET state = 'consumed', reason = 'session_cleared', \
             dispatch_started_at_ms = NULL, dispatch_command_id = NULL, \
             dispatch_worker_epoch = NULL, \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state IN ('enqueued', 'pending_sync')",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    sql::query(
        "UPDATE workflow_notices \
         SET state = 'unknown', reason = 'transcript_cleared', \
             updated_at_ms = MAX(updated_at_ms + 1, ?2) \
         WHERE parent_session_id = ?1 AND state = 'accepted'",
    )
    .bind(session_id)
    .bind(now_ms)
    .execute(&mut **tx)
    .await?;
    Ok(())
}

macro_rules! dispatch {
    ($store:expr, $method:ident($($arg:expr),* $(,)?)) => {
        match &$store.backend {
            StorageBackend::Postgres(db) => db.$method($($arg),*).await,
            StorageBackend::Sqlite(db) => db.$method($($arg),*).await,
        }
    };
}

macro_rules! ask {
    ($store:expr, $method:ident($($arg:expr),*), $read:expr $(,)?) => {
        from_place!($store, WorkflowTables, dispatch!($store, $method($($arg),*)), $read)
    };
}

/// As the main Store sorts them.
fn sort_agents(agents: &mut [WorkflowAgentRecord], at: impl Fn(&WorkflowAgentRecord) -> i64) {
    agents.sort_by(|a, b| (at(a), &a.agent_id).cmp(&(at(b), &b.agent_id)));
}

impl Store {
    async fn moved_workflows(&self) -> Result<bool> {
        Ok(self.stay::<WorkflowTables>().await?.home().is_some())
    }

    /// Whether this session is an agent of a workflow.
    pub async fn session_is_workflow_agent(&self, session_id: &str) -> Result<bool> {
        let session = session_id.to_owned();
        from_place!(
            self,
            WorkflowTables,
            self.is_workflow_agent_in_main(session_id).await,
            move |db| Ok(rows::agent_in(db, &session)?.is_some())
        )
    }

    async fn is_workflow_agent_in_main(&self, session_id: &str) -> Result<bool> {
        Ok(super::eval_sources::read_source!(
            self,
            |pool, _postgres| {
                sql::query_scalar(
                    "SELECT EXISTS(SELECT 1 FROM workflow_agents WHERE session_id = $1)",
                )
                .bind(session_id)
                .fetch_one(pool)
                .await
            }
        )?)
    }

    pub async fn admit_workflow(&self, req: AdmitWorkflow) -> Result<AdmitWorkflowOutcome> {
        if self.moved_workflows().await? {
            return moved::admit(self, req).await;
        }
        let _here = self.change_in_main::<WorkflowTables>().await?;
        dispatch!(self, admit_workflow(req))
    }

    pub async fn mark_workflow_running(
        &self,
        workflow_id: &str,
        run_incarnation: &str,
        now_ms: i64,
    ) -> Result<Option<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let step = Step::Runs {
                incarnation: run_incarnation.into(),
            };
            return there.changed(workflow_id, now_ms, step).await;
        }
        dispatch!(
            self,
            mark_workflow_running(workflow_id, run_incarnation, now_ms)
        )
    }

    pub async fn record_workflow_event(
        &self,
        req: RecordWorkflowEvent,
    ) -> Result<RecordWorkflowEventOutcome> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.event(req).await;
        }
        dispatch!(self, record_workflow_event(req))
    }

    pub async fn settle_workflow_terminal(
        &self,
        req: SettleWorkflowTerminal,
    ) -> Result<Option<SettleWorkflowTerminalOutcome>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.end(req).await;
        }
        dispatch!(self, settle_workflow_terminal(req))
    }

    pub async fn try_consume_sync_wait_notice(
        &self,
        workflow_id: &str,
        owner_boot_id: &str,
        handoff_payload_json: &str,
        now_ms: i64,
    ) -> Result<Option<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let step = Step::Take {
                boot: owner_boot_id.into(),
                payload: handoff_payload_json.into(),
            };
            return there.changed(workflow_id, now_ms, step).await;
        }
        dispatch!(
            self,
            try_consume_sync_wait_notice(workflow_id, owner_boot_id, handoff_payload_json, now_ms)
        )
    }

    pub async fn release_sync_wait_and_enqueue(
        &self,
        workflow_id: &str,
        owner_boot_id: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let boot = owner_boot_id.into();
            return there.did(workflow_id, now_ms, Step::Release { boot }).await;
        }
        dispatch!(
            self,
            release_sync_wait_and_enqueue(workflow_id, owner_boot_id, now_ms)
        )
    }

    pub async fn promote_orphaned_pending_sync_notices(
        &self,
        current_boot_id: &str,
        now_ms: i64,
    ) -> Result<Vec<WorkflowNoticeRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            // The actors tell the parents.
            there.release_lost(current_boot_id, now_ms).await?;
            return Ok(Vec::new());
        }
        dispatch!(
            self,
            promote_orphaned_pending_sync_notices(current_boot_id, now_ms)
        )
    }

    pub async fn mark_workflow_cancelling(
        &self,
        workflow_id: &str,
        set_plan_fence: bool,
        now_ms: i64,
    ) -> Result<Option<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let step = Step::Cancel {
                plan: set_plan_fence,
            };
            return there.changed(workflow_id, now_ms, step).await;
        }
        dispatch!(
            self,
            mark_workflow_cancelling(workflow_id, set_plan_fence, now_ms)
        )
    }

    pub async fn mark_workflows_cancelling_for_parent(
        &self,
        parent_session_id: &str,
        set_plan_fence: bool,
        now_ms: i64,
    ) -> Result<Vec<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let all = there.of_parent(parent_session_id).await?;
            return there.cancel(all, set_plan_fence, now_ms).await;
        }
        dispatch!(
            self,
            mark_workflows_cancelling_for_parent(parent_session_id, set_plan_fence, now_ms)
        )
    }

    pub async fn mark_workflows_cancelling_for_account(
        &self,
        account_id: &str,
        now_ms: i64,
    ) -> Result<Vec<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let all = there.of_account(account_id).await?;
            return there.cancel(all, false, now_ms).await;
        }
        dispatch!(
            self,
            mark_workflows_cancelling_for_account(account_id, now_ms)
        )
    }

    pub async fn mark_workflow_target_cleanup_confirmed(
        &self,
        workflow_id: &str,
        now_ms: i64,
    ) -> Result<Option<WorkflowRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.changed(workflow_id, now_ms, Step::TargetClean).await;
        }
        dispatch!(
            self,
            mark_workflow_target_cleanup_confirmed(workflow_id, now_ms)
        )
    }

    pub async fn get_workflow(
        &self,
        parent_session_id: &str,
        workflow_id: &str,
    ) -> Result<Option<WorkflowRecord>> {
        let of = (parent_session_id.to_owned(), workflow_id.to_owned());
        ask!(
            self,
            get_workflow(parent_session_id, workflow_id),
            move |db| {
                Ok(rows::head_of(db, &of.1)?.filter(|record| record.parent_session_id == of.0))
            }
        )
    }

    pub async fn get_workflow_by_id(&self, workflow_id: &str) -> Result<Option<WorkflowRecord>> {
        let workflow = workflow_id.to_owned();
        ask!(self, get_workflow_by_id(workflow_id), move |db| {
            rows::head_of(db, &workflow)
        })
    }

    pub async fn get_workflow_by_operation(
        &self,
        parent_session_id: &str,
        operation_id: &str,
    ) -> Result<Option<WorkflowRecord>> {
        let of = (parent_session_id.to_owned(), operation_id.to_owned());
        ask!(
            self,
            get_workflow_by_operation(parent_session_id, operation_id),
            move |db| rows::by_operation(db, &of.0, &of.1)
        )
    }

    pub async fn list_workflows(&self, parent_session_id: &str) -> Result<Vec<WorkflowRecord>> {
        let parent = parent_session_id.to_owned();
        ask!(self, list_workflows(parent_session_id), move |db| {
            rows::of_parent(db, &parent)
        })
    }

    pub async fn list_workflow_events(
        &self,
        workflow_id: &str,
        limit: i64,
    ) -> Result<Vec<WorkflowEventRecord>> {
        let limit = limit.clamp(1, 500);
        let workflow = workflow_id.to_owned();
        ask!(self, list_workflow_events(workflow_id, limit), move |db| {
            rows::events(db, &workflow, limit)
        })
    }

    pub async fn list_workflow_agents(
        &self,
        workflow_id: &str,
    ) -> Result<Vec<WorkflowAgentRecord>> {
        let workflow = workflow_id.to_owned();
        ask!(self, list_workflow_agents(workflow_id), move |db| {
            let mut agents = rows::agents(db, &workflow)?;
            sort_agents(&mut agents, |agent| agent.created_at_ms);
            Ok(agents)
        })
    }

    pub async fn non_terminal_or_unconfirmed_workflows(&self) -> Result<Vec<WorkflowRecord>> {
        ask!(self, non_terminal_or_unconfirmed_workflows(), move |db| {
            let mut held = rows::held(db)?;
            held.sort_by(|a, b| {
                (a.updated_at_ms, &a.workflow_id).cmp(&(b.updated_at_ms, &b.workflow_id))
            });
            Ok(held)
        })
    }

    pub async fn active_or_unconfirmed_workflows_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<WorkflowRecord>> {
        let account = account_id.to_owned();
        ask!(
            self,
            active_or_unconfirmed_workflows_for_account(account_id),
            move |db| {
                let mut held = rows::held(db)?;
                held.retain(|record| record.provider_account_id == account);
                held.sort_by(|a, b| {
                    (a.created_at_ms, &a.workflow_id).cmp(&(b.created_at_ms, &b.workflow_id))
                });
                Ok(held)
            }
        )
    }

    pub async fn workflow_notice(
        &self,
        parent_session_id: &str,
        completion_id: &str,
    ) -> Result<Option<WorkflowNoticeRecord>> {
        let of = (parent_session_id.to_owned(), completion_id.to_owned());
        from_place!(
            self,
            NoticeTables,
            dispatch!(self, workflow_notice(parent_session_id, completion_id)),
            move |db| notices::of_workflow(db, &of.0, &of.1)
        )
    }

    pub async fn unsettled_workflow_notices_page(
        &self,
        after: Option<(i64, &str)>,
        limit: i64,
    ) -> Result<Vec<WorkflowNoticeRecord>> {
        let _here = self.change_in_main::<NoticeTables>().await?;
        dispatch!(
            self,
            unsettled_workflow_notices_page(after, limit.clamp(1, 200))
        )
    }

    pub async fn check_or_reserve_workflow_rpc(
        &self,
        workflow_id: &str,
        rpc_id: &str,
        kind: WorkflowRpcKind,
        args_hash: &str,
        now_ms: i64,
    ) -> Result<RpcReserveOutcome> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there
                .reserve(workflow_id, rpc_id, kind, args_hash, now_ms)
                .await;
        }
        dispatch!(
            self,
            check_or_reserve_workflow_rpc(workflow_id, rpc_id, kind, args_hash, now_ms)
        )
    }

    pub async fn admit_workflow_agent_run(
        &self,
        req: AdmitWorkflowAgentRun,
    ) -> Result<AdmitWorkflowAgentOutcome> {
        if self.moved_workflows().await? {
            let answer = moved::add_agent(self, req).await?;
            return answer.context("the workflows moved back");
        }
        let _here = self.change_in_main::<WorkflowTables>().await?;
        dispatch!(self, admit_workflow_agent_run(req))
    }

    pub async fn admit_workflow_agent_turn(
        &self,
        req: AdmitWorkflowAgentTurn,
    ) -> Result<AdmitWorkflowAgentOutcome> {
        if self.moved_workflows().await? {
            let answer = moved::add_turn(self, req).await?;
            return answer.context("the workflows moved back");
        }
        let _here = self.change_in_main::<WorkflowTables>().await?;
        dispatch!(self, admit_workflow_agent_turn(req))
    }

    pub async fn mark_workflow_agent_running(
        &self,
        agent_id: &str,
        expected_turn_seq: i32,
        workspace_path: Option<&str>,
        branch_name: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<WorkflowAgentRecord>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there
                .agent_runs(
                    agent_id,
                    expected_turn_seq,
                    workspace_path,
                    branch_name,
                    now_ms,
                )
                .await;
        }
        dispatch!(
            self,
            mark_workflow_agent_running(
                agent_id,
                expected_turn_seq,
                workspace_path,
                branch_name,
                now_ms
            )
        )
    }

    /// Record that the prompt of a turn is about to be sent to `session_id`.
    /// Only rows after its present end belong to the turn. That end is the
    /// highest of what the session counts, what its transcript has and
    /// `last_seq`, which the Hub may be ahead with.
    pub async fn record_workflow_agent_dispatch(
        &self,
        agent: (&str, &str),
        expected_turn_seq: i32,
        command_id: &str,
        worker_epoch: Option<&str>,
        last_seq: Option<u64>,
        now_ms: i64,
    ) -> Result<bool> {
        let (agent_id, session_id) = agent;
        let stored = {
            let mut rows = self.transcript(session_id).await?;
            rows.bounds(0..u64::MAX).await?.last
        };
        let floor = i64::try_from(stored.max(last_seq).unwrap_or(0))?;
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let step = Step::Dispatch {
                agent: agent_id.into(),
                turn: expected_turn_seq,
                command: command_id.into(),
                epoch: worker_epoch.map(Into::into),
                floor: moved::floor(self, session_id, floor).await?,
            };
            return there.agent_did(agent_id, now_ms, step).await;
        }
        dispatch!(
            self,
            record_workflow_agent_dispatch(
                agent_id,
                expected_turn_seq,
                command_id,
                worker_epoch,
                floor,
                now_ms
            )
        )
    }

    pub async fn stamp_workflow_agent_prompt_echo(
        &self,
        child_session_id: &str,
        echo_seq: i64,
        now_ms: i64,
    ) -> Result<bool> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.echo(child_session_id, echo_seq, now_ms).await;
        }
        dispatch!(
            self,
            stamp_workflow_agent_prompt_echo(child_session_id, echo_seq, now_ms)
        )
    }

    pub async fn record_workflow_agent_finish(
        &self,
        req: RecordWorkflowAgentFinish,
    ) -> Result<RecordWorkflowAgentFinishOutcome> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.finish(req).await;
        }
        dispatch!(self, record_workflow_agent_finish(req))
    }

    pub async fn settle_workflow_agent_turn_end(
        &self,
        req: SettleWorkflowAgentTurnEnd,
    ) -> Result<Option<SettleWorkflowAgentTurnEndOutcome>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.turn_end(req).await;
        }
        dispatch!(self, settle_workflow_agent_turn_end(req))
    }

    pub async fn cancel_workflow_rpc(
        &self,
        workflow_id: &str,
        rpc_id: &str,
        now_ms: i64,
    ) -> Result<CancelWorkflowRpcOutcome> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.cancel_rpc(workflow_id, rpc_id, now_ms).await;
        }
        dispatch!(self, cancel_workflow_rpc(workflow_id, rpc_id, now_ms))
    }

    pub async fn request_workflow_agent_close(
        &self,
        workflow_id: &str,
        agent_id: &str,
        rpc_id: &str,
        args_hash: &str,
        now_ms: i64,
    ) -> Result<WorkflowAgentCloseOutcome> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there
                .close(workflow_id, agent_id, rpc_id, args_hash, now_ms)
                .await;
        }
        dispatch!(
            self,
            request_workflow_agent_close(workflow_id, agent_id, rpc_id, args_hash, now_ms)
        )
    }

    pub async fn update_workflow_agent_cleanup_flags(
        &self,
        agent_id: &str,
        runtime_confirmed: bool,
        target_confirmed: bool,
        session_soft_deleted: bool,
        failed_error: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<WorkflowAgentCleanupOutcome>> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let gone = Gone {
                runtime: runtime_confirmed,
                target: target_confirmed,
                session: session_soft_deleted,
            };
            return there
                .agent_clean(agent_id, gone, failed_error, now_ms)
                .await;
        }
        dispatch!(
            self,
            update_workflow_agent_cleanup_flags(
                agent_id,
                runtime_confirmed,
                target_confirmed,
                session_soft_deleted,
                failed_error,
                now_ms
            )
        )
    }

    pub async fn workflow_agent_by_id(
        &self,
        agent_id: &str,
    ) -> Result<Option<WorkflowAgentRecord>> {
        let agent = agent_id.to_owned();
        ask!(self, workflow_agent_by_id(agent_id), move |db| rows::agent(
            db, &agent
        ))
    }

    pub async fn workflow_agent_by_child_session(
        &self,
        child_session_id: &str,
    ) -> Result<Option<WorkflowAgentRecord>> {
        let session = child_session_id.to_owned();
        ask!(
            self,
            workflow_agent_by_child_session(child_session_id),
            move |db| rows::agent_in(db, &session)
        )
    }

    pub async fn non_confirmed_workflow_agents(&self) -> Result<Vec<WorkflowAgentRecord>> {
        ask!(self, non_confirmed_workflow_agents(), move |db| {
            let mut agents = rows::held_agents(db)?;
            sort_agents(&mut agents, |agent| agent.updated_at_ms);
            Ok(agents)
        })
    }

    pub async fn active_or_unconfirmed_workflow_agents_for_account(
        &self,
        account_id: &str,
    ) -> Result<Vec<WorkflowAgentRecord>> {
        let account = account_id.to_owned();
        ask!(
            self,
            active_or_unconfirmed_workflow_agents_for_account(account_id),
            move |db| {
                let mut agents = rows::held_agents(db)?;
                agents.retain(|agent| agent.provider_account_id == account);
                sort_agents(&mut agents, |agent| agent.created_at_ms);
                Ok(agents)
            }
        )
    }

    pub async fn workflow_rpc_receipt(
        &self,
        workflow_id: &str,
        rpc_id: &str,
    ) -> Result<Option<WorkflowRpcReceiptRecord>> {
        let of = (workflow_id.to_owned(), rpc_id.to_owned());
        ask!(self, workflow_rpc_receipt(workflow_id, rpc_id), move |db| {
            rows::receipt(db, &of.0, &of.1)
        })
    }

    pub async fn mark_workflow_target_purged(&self, workflow_id: &str, now_ms: i64) -> Result<()> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            there.did(workflow_id, now_ms, Step::Purged).await?;
            return Ok(());
        }
        dispatch!(self, mark_workflow_target_purged(workflow_id, now_ms))
    }

    pub async fn list_workflows_pending_target_purge(
        &self,
        limit: i64,
    ) -> Result<Vec<WorkflowRecord>> {
        ask!(
            self,
            list_workflows_pending_target_purge(limit),
            move |db| rows::purgeable(db, limit)
        )
    }

    pub async fn workflow_agent_by_create_rpc_id(
        &self,
        workflow_id: &str,
        create_rpc_id: &str,
    ) -> Result<Option<WorkflowAgentRecord>> {
        let of = (workflow_id.to_owned(), create_rpc_id.to_owned());
        ask!(
            self,
            workflow_agent_by_create_rpc_id(workflow_id, create_rpc_id),
            move |db| rows::created_by(db, &of.0, &of.1)
        )
    }

    pub async fn running_workflow_agents_with_dispatch(&self) -> Result<Vec<WorkflowAgentRecord>> {
        ask!(self, running_workflow_agents_with_dispatch(), move |db| {
            // One that waits, or is not cleaned up, is held too.
            let mut agents = rows::held_agents(db)?;
            agents.retain(|agent| {
                matches!(
                    agent.state,
                    WorkflowAgentState::Starting
                        | WorkflowAgentState::Running
                        | WorkflowAgentState::Stopping
                ) && agent.active_rpc_id.is_some()
                    && agent.active_dispatch_command_id.is_some()
            });
            sort_agents(&mut agents, |agent| agent.updated_at_ms);
            Ok(agents)
        })
    }

    pub async fn fail_orphaned_pending_rpc_receipts(
        &self,
        older_than_ms: i64,
        now_ms: i64,
    ) -> Result<u64> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            return there.fail_lost(older_than_ms, now_ms).await;
        }
        dispatch!(
            self,
            fail_orphaned_pending_rpc_receipts(older_than_ms, now_ms)
        )
    }

    pub async fn settle_workflow_rpc_failure(
        &self,
        workflow_id: &str,
        rpc_id: &str,
        code: &str,
        message: &str,
        now_ms: i64,
    ) -> Result<bool> {
        let stay = self.stay::<WorkflowTables>().await?;
        if let Some(there) = moved::there(self, &stay)? {
            let step = Step::FailRpc {
                rpc: rpc_id.into(),
                code: code.into(),
                message: message.into(),
            };
            return there.did(workflow_id, now_ms, step).await;
        }
        dispatch!(
            self,
            settle_workflow_rpc_failure(workflow_id, rpc_id, code, message, now_ms)
        )
    }

    pub async fn durable_session_events_after(
        &self,
        session_id: &str,
        after_seq: i64,
        limit: i64,
    ) -> Result<Vec<(i64, serde_json::Value)>> {
        let page = Find {
            range: u64::try_from(after_seq.saturating_add(1)).unwrap_or(0)..u64::MAX,
            limit: usize::try_from(limit)?,
            ..Find::default()
        };
        let rows = self.transcript(session_id).await?.find(&page).await?;
        rows.into_iter()
            .map(|row| Ok((i64::try_from(row.seq)?, row.payload)))
            .collect()
    }
}
