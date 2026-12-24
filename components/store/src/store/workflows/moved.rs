//! What the host says about workflows that are in the Home ledger. The actor decides
//! by the same rules as the statements of the main Store, and commits. What the host
//! needs beyond its answer is read from the rows afterwards.
//!
//! No answer means that nobody knows whether it was done. The caller gets an error,
//! and nothing here says it again.
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};

use super::{
    AdmitWorkflow, AdmitWorkflowAgentOutcome as Admitted, AdmitWorkflowAgentRun,
    AdmitWorkflowAgentTurn, AdmitWorkflowOutcome, CancelWorkflowRpcOutcome,
    RecordWorkflowAgentFinish, RecordWorkflowAgentFinishOutcome as Finished, RecordWorkflowEvent,
    RecordWorkflowEventOutcome as EventOutcome, RpcReserveOutcome as Reserved,
    SettleWorkflowAgentTurnEnd, SettleWorkflowAgentTurnEndOutcome, SettleWorkflowTerminal,
    SettleWorkflowTerminalOutcome, WORKFLOW_FINISH_JSON_MAX_BYTES, WorkflowAgentCleanupOutcome,
    WorkflowAgentCloseOutcome as Close, WorkflowAgentRecord, WorkflowRecord, WorkflowRpcKind,
    WorkflowRpcReceiptRecord,
    ledger::{self as rows, WorkflowCommands, WorkflowTables},
    rules::Gone,
    steps::{Command, Reply, Step},
};
use crate::store::{
    StorageBackend, Store,
    child_capacity::{check_account_active_pg, check_account_active_sqlite},
    ledger_place::{Home, Stay, main},
    observed_sql as sql,
};

/// The workflows in the open Home.
pub(super) struct There<'a> {
    home: &'a Arc<Home>,
    actors: Arc<dyn WorkflowCommands>,
}

/// `None`: they are in the main Store.
pub(super) fn there<'a>(store: &Store, stay: &'a Stay<'_>) -> Result<Option<There<'a>>> {
    let Some(home) = stay.home() else {
        return Ok(None);
    };
    let actors = store.moved.workflow_commands.get()?;
    Ok(Some(There { home, actors }))
}

fn unexpected<T>(reply: &Reply) -> Result<T> {
    bail!("the workflow answered {reply:?}")
}

fn done(reply: &Reply) -> Result<bool> {
    match reply {
        Reply::Yes => Ok(true),
        Reply::No | Reply::Unknown => Ok(false),
        other => unexpected(other),
    }
}

impl There<'_> {
    async fn say(&self, workflow: &str, at_ms: i64, step: Step) -> Result<Reply> {
        let command = Command { at_ms, step };
        self.actors.step(workflow, command).await
    }

    async fn head(&self, workflow: &str) -> Result<WorkflowRecord> {
        let id = workflow.to_owned();
        let read = move |db: &_| rows::head_of(db, &id);
        let head = self.home.read::<WorkflowTables, _>(read).await?;
        head.with_context(|| format!("the workflow {workflow} is gone"))
    }

    async fn agent(&self, agent: &str) -> Result<Option<WorkflowAgentRecord>> {
        let agent = agent.to_owned();
        let read = move |db: &_| rows::agent(db, &agent);
        self.home.read::<WorkflowTables, _>(read).await
    }

    async fn known_agent(&self, agent: &str) -> Result<WorkflowAgentRecord> {
        let found = self.agent(agent).await?;
        found.with_context(|| format!("the agent {agent} is gone"))
    }

    async fn receipt(&self, workflow: &str, rpc: &str) -> Result<WorkflowRpcReceiptRecord> {
        let of = (workflow.to_owned(), rpc.to_owned());
        let read = move |db: &_| rows::receipt(db, &of.0, &of.1);
        let found = self.home.read::<WorkflowTables, _>(read).await?;
        found.with_context(|| format!("the request {rpc} of {workflow} is gone"))
    }

    /// The workflow, if the step did something.
    pub(super) async fn changed(
        &self,
        workflow: &str,
        now_ms: i64,
        step: Step,
    ) -> Result<Option<WorkflowRecord>> {
        if !self.did(workflow, now_ms, step).await? {
            return Ok(None);
        }
        self.head(workflow).await.map(Some)
    }

    pub(super) async fn did(&self, workflow: &str, now_ms: i64, step: Step) -> Result<bool> {
        done(&self.say(workflow, now_ms, step).await?)
    }

    pub(super) async fn event(&self, new: RecordWorkflowEvent) -> Result<EventOutcome> {
        let (id, rpc, now_ms) = (new.workflow_id.clone(), new.rpc_id.clone(), new.now_ms);
        let step = Step::Event { new: Box::new(new) };
        Ok(match self.say(&id, now_ms, step).await? {
            Reply::Event { seq } => {
                let of = id.clone();
                let read = move |db: &_| rows::event(db, &of, seq);
                let event = self.home.read::<WorkflowTables, _>(read).await?;
                EventOutcome::Recorded(event.context("the event is gone")?)
            }
            Reply::Replay => EventOutcome::Replay(self.receipt(&id, &rpc).await?),
            Reply::Unknown => EventOutcome::WorkflowNotRunning,
            Reply::Refused { code, .. } => match code.as_str() {
                "budget_exceeded" => EventOutcome::BudgetExceeded,
                "cancelled" => EventOutcome::Cancelled,
                "conflict" => EventOutcome::Conflict,
                "workflow_not_running" => EventOutcome::WorkflowNotRunning,
                other => bail!("refused: {other}"),
            },
            other => return unexpected(&other),
        })
    }

    /// The actor has told the parent, so there is no notice for the caller.
    pub(super) async fn end(
        &self,
        end: SettleWorkflowTerminal,
    ) -> Result<Option<SettleWorkflowTerminalOutcome>> {
        let (id, now_ms) = (end.workflow_id.clone(), end.now_ms);
        let end = Box::new(end);
        let stopped = match self.say(&id, now_ms, Step::End { end }).await? {
            Reply::Ended { stopped } => stopped,
            Reply::No | Reply::Unknown => return Ok(None),
            other => return unexpected(&other),
        };
        let mut stopped_agents = Vec::new();
        for agent in stopped {
            stopped_agents.push(self.known_agent(&agent).await?);
        }
        Ok(Some(SettleWorkflowTerminalOutcome {
            workflow: self.head(&id).await?,
            notice: None,
            stopped_agents,
        }))
    }

    /// Give up on the callers of other processes, and on those that waited too long.
    pub(super) async fn release_lost(&self, boot: &str, now_ms: i64) -> Result<()> {
        for run in self.home.read::<WorkflowTables, _>(rows::awaited).await? {
            let boot = boot.into();
            self.did(&run, now_ms, Step::ReleaseLost { boot }).await?;
        }
        Ok(())
    }

    /// Stop those of `all` that run.
    pub(super) async fn cancel(
        &self,
        all: Vec<WorkflowRecord>,
        plan: bool,
        now_ms: i64,
    ) -> Result<Vec<WorkflowRecord>> {
        let mut cancelled = Vec::new();
        for run in all.into_iter().filter(|run| run.state.is_active()) {
            let step = Step::Cancel { plan };
            cancelled.extend(self.changed(&run.workflow_id, now_ms, step).await?);
        }
        Ok(cancelled)
    }

    pub(super) async fn of_parent(&self, parent: &str) -> Result<Vec<WorkflowRecord>> {
        let parent = parent.to_owned();
        let read = move |db: &_| rows::of_parent(db, &parent);
        self.home.read::<WorkflowTables, _>(read).await
    }

    pub(super) async fn of_account(&self, account: &str) -> Result<Vec<WorkflowRecord>> {
        let mut all = self.home.read::<WorkflowTables, _>(rows::held).await?;
        all.retain(|run| run.provider_account_id == account);
        Ok(all)
    }

    pub(super) async fn reserve(
        &self,
        workflow: &str,
        rpc: &str,
        kind: WorkflowRpcKind,
        args_hash: &str,
        now_ms: i64,
    ) -> Result<Reserved> {
        let step = Step::Reserve {
            rpc: rpc.into(),
            kind,
            args_hash: args_hash.into(),
        };
        Ok(match self.say(workflow, now_ms, step).await? {
            Reply::Yes => Reserved::Reserved,
            Reply::Replay => Reserved::Replay(self.receipt(workflow, rpc).await?),
            Reply::Unknown => Reserved::WorkflowNotRunning,
            Reply::Refused { code, .. } => match code.as_str() {
                "budget_exceeded" => Reserved::BudgetExceeded,
                "cancelled" => Reserved::Cancelled,
                "conflict" => Reserved::Conflict,
                "workflow_not_running" => Reserved::WorkflowNotRunning,
                other => bail!("refused: {other}"),
            },
            other => return unexpected(&other),
        })
    }

    async fn added(&self, workflow: &str, rpc: &str, reply: Reply) -> Result<Admitted> {
        Ok(match reply {
            Reply::Agent { agent } => Admitted::Admitted(Box::new(self.known_agent(&agent).await?)),
            Reply::Replay => Admitted::ReceiptSettled(self.receipt(workflow, rpc).await?),
            Reply::Unknown => Admitted::AgentNotFound,
            Reply::Refused { code, again } => match code.as_str() {
                "workflow_not_running" => Admitted::WorkflowNotRunning,
                "cancelled" => Admitted::ReceiptCancelled,
                "account_stopped" => Admitted::AccountStopped,
                "agent_not_waiting" => Admitted::AgentNotWaiting,
                "agent_single_shot" => Admitted::AgentSingleShot,
                "turn_limit" => Admitted::TurnLimitExceeded,
                "total_agents_limit" => Admitted::TotalAgentsLimitExceeded,
                "retained_handle_limit" => Admitted::RetainedHandleLimitExceeded,
                "machine_total_child_limit" if !again => Admitted::PermanentCapacityExhausted,
                code => Admitted::RetryableCapacity {
                    reason: ROOM_LATER
                        .into_iter()
                        .find(|reason| *reason == code)
                        .with_context(|| format!("refused: {code}"))?,
                },
            },
            other => return unexpected(&other),
        })
    }

    pub(super) async fn agent_runs(
        &self,
        agent: &str,
        turn: i32,
        workspace: Option<&str>,
        branch: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<WorkflowAgentRecord>> {
        let step = Step::AgentRuns {
            agent: agent.into(),
            turn,
            workspace: workspace.map(Into::into),
            branch: branch.map(Into::into),
        };
        if !self.agent_did(agent, now_ms, step).await? {
            return Ok(None);
        }
        self.agent(agent).await
    }

    /// False too if there is no such agent.
    pub(super) async fn agent_did(&self, agent: &str, now_ms: i64, step: Step) -> Result<bool> {
        let Some(found) = self.agent(agent).await? else {
            return Ok(false);
        };
        self.did(&found.workflow_id, now_ms, step).await
    }

    pub(super) async fn echo(&self, session: &str, seq: i64, now_ms: i64) -> Result<bool> {
        let of = session.to_owned();
        let read = move |db: &_| rows::agent_in(db, &of);
        let Some(agent) = self.home.read::<WorkflowTables, _>(read).await? else {
            return Ok(false);
        };
        let session = session.into();
        self.did(&agent.workflow_id, now_ms, Step::Echo { session, seq })
            .await
    }

    pub(super) async fn finish(&self, finish: RecordWorkflowAgentFinish) -> Result<Finished> {
        ensure!(
            finish.finish_json.len() <= WORKFLOW_FINISH_JSON_MAX_BYTES,
            "finish_json exceeds 240 KiB cap"
        );
        let Some(agent) = self.agent(&finish.agent_id).await? else {
            return Ok(Finished::AgentNotRunning);
        };
        let now_ms = finish.now_ms;
        let step = Step::Finish {
            finish: Box::new(finish),
        };
        Ok(match self.say(&agent.workflow_id, now_ms, step).await? {
            Reply::Yes => Finished::Recorded(Box::new(self.known_agent(&agent.agent_id).await?)),
            Reply::Refused { code, .. } => match code.as_str() {
                "already_finished" => Finished::AlreadyFinished,
                "invalid_turn_or_token" => Finished::InvalidTurnOrToken,
                "agent_not_running" => Finished::AgentNotRunning,
                other => bail!("refused: {other}"),
            },
            other => return unexpected(&other),
        })
    }

    pub(super) async fn turn_end(
        &self,
        end: SettleWorkflowAgentTurnEnd,
    ) -> Result<Option<SettleWorkflowAgentTurnEndOutcome>> {
        let Some(agent) = self.agent(&end.agent_id).await? else {
            return Ok(None);
        };
        let (id, now_ms) = (agent.agent_id, end.now_ms);
        let end = Box::new(end);
        let said = self.say(&agent.workflow_id, now_ms, Step::TurnEnd { end });
        Ok(match said.await? {
            Reply::TurnEnd { rpc, state } => {
                let receipt = self.receipt(&agent.workflow_id, &rpc).await?;
                Some(SettleWorkflowAgentTurnEndOutcome {
                    agent: self.known_agent(&id).await?,
                    rpc_id: rpc,
                    receipt_state: state,
                    response_json: receipt.response_json,
                })
            }
            Reply::No | Reply::Unknown => None,
            other => return unexpected(&other),
        })
    }

    pub(super) async fn cancel_rpc(
        &self,
        workflow: &str,
        rpc: &str,
        now_ms: i64,
    ) -> Result<CancelWorkflowRpcOutcome> {
        let step = Step::CancelRpc { rpc: rpc.into() };
        let (cancelled, already_settled, agent) = match self.say(workflow, now_ms, step).await? {
            Reply::Cancelled {
                cancelled,
                settled,
                agent,
            } => (cancelled, settled, agent),
            Reply::Unknown => (false, None, None),
            other => return unexpected(&other),
        };
        Ok(CancelWorkflowRpcOutcome {
            cancelled,
            already_settled,
            affected_agent: match agent {
                Some(agent) => Some(self.known_agent(&agent).await?),
                None => None,
            },
        })
    }

    pub(super) async fn close(
        &self,
        workflow: &str,
        agent: &str,
        rpc: &str,
        args_hash: &str,
        now_ms: i64,
    ) -> Result<Close> {
        let step = Step::CloseAgent {
            agent: agent.into(),
            rpc: rpc.into(),
            args_hash: args_hash.into(),
        };
        Ok(match self.say(workflow, now_ms, step).await? {
            Reply::Yes => Close::Closed(Box::new(self.known_agent(agent).await?)),
            Reply::Replay => Close::Replay(self.receipt(workflow, rpc).await?),
            Reply::Unknown => Close::AgentNotFound,
            Reply::Refused { code, .. } if code == "conflict" => Close::Conflict,
            other => return unexpected(&other),
        })
    }

    pub(super) async fn agent_clean(
        &self,
        agent: &str,
        gone: Gone,
        error: Option<&str>,
        now_ms: i64,
    ) -> Result<Option<WorkflowAgentCleanupOutcome>> {
        let Some(found) = self.agent(agent).await? else {
            return Ok(None);
        };
        let step = Step::AgentClean {
            agent: agent.into(),
            gone,
            error: error.map(Into::into),
        };
        Ok(match self.say(&found.workflow_id, now_ms, step).await? {
            Reply::Clean { last } => Some(WorkflowAgentCleanupOutcome {
                agent: self.known_agent(agent).await?,
                workflow_confirmed: last,
            }),
            Reply::Unknown => None,
            other => return unexpected(&other),
        })
    }

    pub(super) async fn fail_lost(&self, older_than_ms: i64, now_ms: i64) -> Result<u64> {
        let mut failed = 0;
        for run in self.home.read::<WorkflowTables, _>(rows::asking).await? {
            let step = Step::FailLost { older_than_ms };
            match self.say(&run, now_ms, step).await? {
                Reply::Failed { requests } => failed += requests,
                Reply::Unknown => {}
                other => return unexpected(&other),
            }
        }
        Ok(failed)
    }
}

/// Why there may be room later. The words of the rules.
const ROOM_LATER: [&str; 3] = [
    "workflow_active_turn_limit",
    "machine_active_child_limit",
    "machine_total_child_limit",
];

/// Whether the account may do more work now. A revocation that begins later finds
/// the agent in the ledger, and refuses its prompt.
async fn may_work(store: &Store, owner: &str, account: &str) -> Result<bool> {
    macro_rules! check {
        ($db:expr, $check:path) => {{
            let mut tx = sql::begin(&$db.pool).await?;
            let may = $check(&mut tx, owner, account).await?;
            sql::rollback(tx).await?;
            may
        }};
    }
    Ok(match &store.backend {
        StorageBackend::Postgres(db) => check!(db, check_account_active_pg),
        StorageBackend::Sqlite(db) => check!(db, check_account_active_sqlite),
    })
}

/// A new workflow, whose parent grants a lease for it. The caller may ask the Machine
/// to start the one that is admitted, and nobody may ask again.
pub(super) async fn admit(store: &Store, new: AdmitWorkflow) -> Result<AdmitWorkflowOutcome> {
    if !may_work(store, &new.owner_user_id, &new.provider_account_id).await? {
        return Ok(AdmitWorkflowOutcome::AccountStopped);
    }
    let parent = new.parent_session_id.clone();
    let owner = store.managed_call_parent_owner(&parent).await?;
    if owner.unwrap_or_default() != new.owner_user_id {
        return Ok(AdmitWorkflowOutcome::ParentMissingOrTrashed);
    }
    let reply = store.moved.new_work.get()?.workflow(new).await?;
    let (id, first) = match reply {
        None => return Ok(AdmitWorkflowOutcome::ParentMissingOrTrashed),
        Some(Reply::Workflow { workflow, first }) => (workflow, first),
        Some(Reply::Refused { code, .. }) => {
            return Ok(match code.as_str() {
                "operation_conflict" => AdmitWorkflowOutcome::OperationConflict,
                "session_workflow_limit" => AdmitWorkflowOutcome::SessionConcurrencyLimit,
                "machine_workflow_limit" => AdmitWorkflowOutcome::MachineConcurrencyLimit,
                other => bail!("a new workflow was refused with {other}"),
            });
        }
        Some(other) => return unexpected(&other),
    };
    let record = store.get_workflow_by_id(&id).await?;
    let record = Box::new(record.with_context(|| format!("the workflow {id} is gone"))?);
    Ok(if first {
        AdmitWorkflowOutcome::Admitted(record)
    } else {
        AdmitWorkflowOutcome::IdempotentReplay(record)
    })
}

/// One more child on a Machine, counted over both places. `None`: the workflows are
/// in the main Store.
pub(super) async fn add_agent(
    store: &Store,
    new: AdmitWorkflowAgentRun,
) -> Result<Option<Admitted>> {
    let admission = store.admission().await?;
    let Some(there) = there(store, admission.workflows())? else {
        return Ok(None);
    };
    if !may_work(store, &new.owner_user_id, &new.provider_account_id).await? {
        return Ok(Some(Admitted::AccountStopped));
    }
    let others = store
        .other_children(&admission, &new.runtime_machine_id)
        .await?;
    let (id, rpc, now_ms) = (new.workflow_id.clone(), new.rpc_id.clone(), new.now_ms);
    let new = Box::new(new);
    let reply = there
        .say(&id, now_ms, Step::AddAgent { new, others })
        .await?;
    if reply == Reply::Unknown {
        return Ok(Some(Admitted::WorkflowNotRunning));
    }
    there.added(&id, &rpc, reply).await.map(Some)
}

/// The same for one more turn of an agent.
pub(super) async fn add_turn(
    store: &Store,
    new: AdmitWorkflowAgentTurn,
) -> Result<Option<Admitted>> {
    let admission = store.admission().await?;
    let Some(there) = there(store, admission.workflows())? else {
        return Ok(None);
    };
    if !may_work(store, &new.owner_user_id, &new.provider_account_id).await? {
        return Ok(Some(Admitted::AccountStopped));
    }
    let others = store
        .other_children(&admission, &new.runtime_machine_id)
        .await?;
    let (id, rpc, now_ms) = (new.workflow_id.clone(), new.rpc_id.clone(), new.now_ms);
    let new = Box::new(new);
    let reply = there
        .say(&id, now_ms, Step::AddTurn { new, others })
        .await?;
    there.added(&id, &rpc, reply).await.map(Some)
}

/// As the main Store does: rows that the session has counted belong to no turn.
pub(super) async fn floor(store: &Store, session: &str, floor: i64) -> Result<i64> {
    let counted: Option<i64> = main!(
        store,
        db,
        sql::query_scalar("SELECT CAST(next_seq AS BIGINT) - 1 FROM sessions WHERE id = $1")
            .bind(session)
            .fetch_optional(&db.pool)
            .await?
    );
    Ok(counted.unwrap_or(0).max(floor))
}
