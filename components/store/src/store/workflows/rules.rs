//! What happens to a workflow with its agents and receipts, apart from any
//! database. The statements in `queries.rs` and `agent_queries.rs` do the same,
//! and a test compares them.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::agent_queries::{build_turn_error_response_json, classify_turn_end_outcome};
use super::types::{
    AdmitWorkflow as New, AdmitWorkflowAgentOutcome as AgentAdmission, AdmitWorkflowAgentRun,
    AdmitWorkflowAgentTurn, CancelWorkflowRpcOutcome as RpcCancel, MAX_ACTIVE_TURNS_PER_WORKFLOW,
    MAX_CONCURRENT_WORKFLOWS_PER_MACHINE, MAX_CONCURRENT_WORKFLOWS_PER_SESSION,
    MAX_RETAINED_HANDLES_PER_WORKFLOW, MAX_TOTAL_AGENTS_PER_WORKFLOW, MAX_TURNS_PER_WORKFLOW_AGENT,
    MAX_WORKFLOW_EVENT_BYTES, MAX_WORKFLOW_EVENTS, MAX_WORKFLOW_RECEIPTS,
    RecordWorkflowAgentFinish as Finish, RecordWorkflowAgentFinishOutcome as Finished,
    RecordWorkflowEvent as NewEvent, RecordWorkflowEventOutcome as EventOutcome,
    RpcReserveOutcome as Reserve, SettleWorkflowAgentTurnEnd as TurnEnd,
    SettleWorkflowAgentTurnEndOutcome as TurnEnded, SettleWorkflowTerminal as End,
    WORKFLOW_ERROR_MAX_BYTES, WORKFLOW_EVENT_BODY_MAX_BYTES, WORKFLOW_NOTICE_TEXT_MAX_BYTES,
    WORKFLOW_OUTPUT_TAIL_MAX_BYTES, WorkflowAgentCloseOutcome as Close,
    WorkflowAgentRecord as Agent, WorkflowAgentState as AgentState,
    WorkflowCleanupState as Cleanup, WorkflowEventKind as EventKind, WorkflowEventRecord as Event,
    WorkflowHandoffState as Handoff, WorkflowRecord as Record, WorkflowRpcKind as RpcKind,
    WorkflowRpcReceiptRecord as Receipt, WorkflowRpcState as RpcState, WorkflowState as State,
};
use crate::store::{
    background_commands::sanitize_store_text,
    child_capacity::{
        MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE, MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE,
        MachineChildCapRejection,
    },
};

/// How many workflows are open before a new one starts.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Counts {
    pub session: i64,
    pub machine: i64,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Full {
    Session,
    Machine,
}

/// Why one more workflow may not start.
#[must_use]
pub fn over_limit(counts: Counts) -> Option<Full> {
    if counts.session >= MAX_CONCURRENT_WORKFLOWS_PER_SESSION {
        return Some(Full::Session);
    }
    (counts.machine >= MAX_CONCURRENT_WORKFLOWS_PER_MACHINE).then_some(Full::Machine)
}

/// What the children on a runtime Machine leave room for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Room {
    /// Why there is no room for one more child, or one more turn.
    pub full: Option<MachineChildCapRejection>,
    /// A child there works or is being stopped, so there may be room later.
    pub progressing: bool,
}

/// The agents on a Machine, of any workflow or of one kind of other work.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Load {
    /// They have a turn.
    pub active: i64,
    /// Not over, or not cleaned up.
    pub total: i64,
    /// One of them works or is being stopped.
    pub progressing: bool,
}

impl Load {
    /// The room for one more turn, of a new agent if `new`.
    #[must_use]
    pub const fn room(self, others: Self, new: bool) -> Room {
        let full = if self.active + others.active >= MAX_ACTIVE_DURABLE_CHILDREN_PER_MACHINE {
            Some(MachineChildCapRejection::ActiveLimit)
        } else if new && self.total + others.total >= MAX_TOTAL_DURABLE_CHILDREN_PER_MACHINE {
            Some(MachineChildCapRejection::TotalLimit)
        } else {
            None
        };
        Room {
            full,
            progressing: self.progressing || others.progressing,
        }
    }
}

/// One workflow, and what a step of it can touch.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Run {
    pub record: Record,
    /// All of them, in the order of their creation. A row of its own each.
    #[serde(skip)]
    pub agents: Vec<Agent>,
    /// Those that the step can touch. A row of its own each.
    #[serde(skip)]
    pub receipts: BTreeMap<String, Receipt>,
    pub receipt_count: i64,
    pub event_count: i64,
    /// Characters, not bytes, as the statements count them.
    pub event_length: i64,
    /// The text for the parent, while the caller may still take the result.
    pub held_notice: Option<String>,
}

/// How a workflow ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Ended {
    /// The notice, if the parent is to be told now.
    pub tell: Option<String>,
    /// These work no more.
    pub stopped: Vec<String>,
}

fn later(updated_at_ms: &mut i64, now_ms: i64) {
    *updated_at_ms = now_ms.max(*updated_at_ms + 1);
}

const fn runs(state: State) -> bool {
    matches!(state, State::Starting | State::Running)
}

const fn works(state: AgentState) -> bool {
    matches!(state, AgentState::Starting | AgentState::Running)
}

const fn is_open(state: AgentState) -> bool {
    works(state) || matches!(state, AgentState::Waiting)
}

const fn cleanup(confirmed: bool) -> Cleanup {
    if confirmed {
        Cleanup::Confirmed
    } else {
        Cleanup::Unconfirmed
    }
}

fn stop(agent: &mut Agent, now_ms: i64) {
    if is_open(agent.state) {
        agent.state = AgentState::Stopping;
    }
    later(&mut agent.updated_at_ms, now_ms);
}

fn count(found: usize) -> i64 {
    i64::try_from(found).unwrap_or(i64::MAX)
}

impl Record {
    /// It counts against the limits: it runs, or its cleanup is not confirmed.
    #[must_use]
    pub fn is_held(&self) -> bool {
        self.state.is_active() || self.cleanup_state != Cleanup::Confirmed
    }

    /// Nothing is left to do but to let its Machine forget it.
    #[must_use]
    pub fn is_purgeable(&self) -> bool {
        self.state.is_terminal() && !self.is_held() && !self.target_purged
    }

    fn end_wait(&mut self) {
        self.sync_wait_reserved = false;
        self.sync_wait_owner = None;
        self.sync_wait_lease_until_ms = None;
    }

    /// The caller in `boot` still waits for the result.
    fn is_awaited(&self, boot: &str, now_ms: i64) -> bool {
        self.sync_wait_reserved
            && self.sync_wait_owner.as_deref() == Some(boot)
            && self
                .sync_wait_lease_until_ms
                .is_some_and(|until| until > now_ms)
    }
}

impl Agent {
    /// It has a turn.
    #[must_use]
    pub const fn works(&self) -> bool {
        works(self.state)
    }

    #[must_use]
    pub fn progresses(&self) -> bool {
        self.works()
            || (self.state == AgentState::Stopping && self.cleanup_state != Cleanup::Confirmed)
    }

    /// It counts against the Machine: it is not over, or its cleanup is not
    /// confirmed.
    #[must_use]
    pub fn is_held(&self) -> bool {
        !(self.state.is_terminal() && self.cleanup_state == Cleanup::Confirmed)
    }
}

/// A workflow that may start.
#[must_use]
pub fn admitted(new: New) -> Run {
    let record = Record {
        workflow_id: new.workflow_id,
        run_incarnation: new.run_incarnation,
        parent_session_id: new.parent_session_id,
        owner_user_id: new.owner_user_id,
        provider_account_id: new.provider_account_id,
        runtime_machine_id: new.runtime_machine_id,
        target_machine_id: new.target_machine_id,
        operation_id: new.operation_id,
        args_hash: new.args_hash,
        description: sanitize_store_text(&new.description, 512),
        cwd: sanitize_store_text(&new.cwd, 4096),
        script_path: new.script_path.map(|path| sanitize_store_text(&path, 4096)),
        admitted_mode_rev: new.admitted_mode_rev,
        plan_fence_pending: false,
        parent_cutoff_seq: new.parent_cutoff_seq,
        trajectory_snapshot_json: new.trajectory_snapshot_json,
        definitions_json: new.definitions_json,
        clear_generation: 0,
        sync_wait_reserved: new.sync_wait_reserved,
        sync_wait_owner: new.sync_wait_owner,
        sync_wait_lease_until_ms: new.sync_wait_lease_until_ms,
        handoff_state: Handoff::Pending,
        handoff_payload_json: None,
        state: State::Starting,
        cleanup_state: Cleanup::Unconfirmed,
        target_cleanup_confirmed: false,
        target_purged: false,
        current_phase: None,
        exit_code: None,
        error_line: None,
        error_message: None,
        output_tail: String::new(),
        output_total_bytes: 0,
        output_truncated: false,
        deadline_ms: new.deadline_ms,
        created_at_ms: new.now_ms,
        started_at_ms: None,
        finished_at_ms: None,
        updated_at_ms: new.now_ms,
    };
    Run {
        record,
        agents: Vec::new(),
        receipts: BTreeMap::new(),
        receipt_count: 0,
        event_count: 0,
        event_length: 0,
        held_notice: None,
    }
}

impl Run {
    #[must_use]
    pub fn agent(&self, id: &str) -> Option<&Agent> {
        self.agents.iter().find(|agent| agent.agent_id == id)
    }

    fn agent_mut(&mut self, id: &str) -> Option<&mut Agent> {
        self.agents.iter_mut().find(|agent| agent.agent_id == id)
    }

    fn agents_clean(&self) -> bool {
        let mut agents = self.agents.iter();
        agents.all(|agent| agent.cleanup_state == Cleanup::Confirmed)
    }

    fn working(&self) -> i64 {
        count(
            self.agents
                .iter()
                .filter(|agent| works(agent.state))
                .count(),
        )
    }

    /// The Machine runs the script.
    pub fn run(&mut self, incarnation: &str, now_ms: i64) -> bool {
        let record = &mut self.record;
        let starts = record.state == State::Starting && record.run_incarnation == incarnation;
        if starts {
            record.state = State::Running;
            record.started_at_ms.get_or_insert(now_ms);
            later(&mut record.updated_at_ms, now_ms);
        }
        starts
    }

    pub fn event(&mut self, new: NewEvent) -> EventOutcome {
        if !runs(self.record.state) {
            return EventOutcome::WorkflowNotRunning;
        }
        if let Some(receipt) = self.receipts.get(&new.rpc_id) {
            return if receipt.state == RpcState::Cancelled {
                EventOutcome::Cancelled
            } else if receipt.args_hash != new.args_hash {
                EventOutcome::Conflict
            } else {
                EventOutcome::Replay(receipt.clone())
            };
        }
        let body = sanitize_store_text(&new.body, WORKFLOW_EVENT_BODY_MAX_BYTES);
        if self.event_count >= MAX_WORKFLOW_EVENTS
            || self.event_length.saturating_add(count(body.len())) > MAX_WORKFLOW_EVENT_BYTES
            || self.receipt_count >= MAX_WORKFLOW_RECEIPTS
        {
            return EventOutcome::BudgetExceeded;
        }
        // Events are never deleted, so the last number is their count.
        let seq = self.event_count + 1;
        self.event_count = seq;
        self.event_length += count(body.chars().count());
        let kind = match new.kind {
            EventKind::Log => RpcKind::Log,
            EventKind::Phase => RpcKind::Phase,
        };
        self.add(Receipt {
            workflow_id: new.workflow_id.clone(),
            rpc_id: new.rpc_id,
            kind,
            args_hash: new.args_hash,
            state: RpcState::Completed,
            response_json: Some(serde_json::json!({ "seq": seq }).to_string()),
            agent_id: None,
            created_at_ms: new.now_ms,
            updated_at_ms: new.now_ms,
        });
        let phase_name = new.phase_name.map(|name| sanitize_store_text(&name, 256));
        if new.kind == EventKind::Phase {
            let phase = phase_name.clone().unwrap_or_else(|| body.clone());
            self.record.current_phase = Some(phase);
            later(&mut self.record.updated_at_ms, new.now_ms);
        }
        EventOutcome::Recorded(Event {
            workflow_id: new.workflow_id,
            seq,
            kind: new.kind,
            phase_name,
            body,
            created_at_ms: new.now_ms,
        })
    }

    fn add(&mut self, receipt: Receipt) {
        self.receipt_count += 1;
        self.receipts.insert(receipt.rpc_id.clone(), receipt);
    }

    /// The first end counts. `None`: it had ended before. `parent_gone`: the
    /// parent was deleted.
    pub fn end(&mut self, end: End, parent_gone: bool) -> Option<Ended> {
        let clean = self.agents_clean();
        let now_ms = end.now_ms;
        if self.record.state.is_terminal() {
            if end.target_cleanup_confirmed && !self.record.target_cleanup_confirmed {
                self.record.target_cleanup_confirmed = true;
                self.record.cleanup_state = cleanup(clean);
                later(&mut self.record.updated_at_ms, now_ms);
            }
            return None;
        }
        let stopped = self.stop_agents(now_ms);
        let record = &mut self.record;
        let silent = end.suppress_notice || record.clear_generation > 0 || parent_gone;
        let awaited = !silent && record.is_awaited(&end.current_boot_id, now_ms);
        record.state = end.terminal_state;
        record.target_cleanup_confirmed |= end.target_cleanup_confirmed;
        record.cleanup_state = cleanup(record.target_cleanup_confirmed && clean);
        record.sync_wait_reserved = awaited;
        record.handoff_state = if silent {
            Handoff::Suppressed
        } else if awaited {
            Handoff::Pending
        } else {
            Handoff::AsyncEnqueued
        };
        record.exit_code = end.exit_code;
        record.error_line = end.error_line;
        record.error_message = end
            .error_message
            .map(|text| sanitize_store_text(&text, WORKFLOW_ERROR_MAX_BYTES));
        record.output_tail = sanitize_store_text(&end.output_tail, WORKFLOW_OUTPUT_TAIL_MAX_BYTES);
        record.output_total_bytes = end.output_total_bytes;
        record.output_truncated = end.output_truncated;
        record.finished_at_ms.get_or_insert(now_ms);
        later(&mut record.updated_at_ms, now_ms);
        let text = sanitize_store_text(&end.notice_text, WORKFLOW_NOTICE_TEXT_MAX_BYTES);
        if awaited {
            self.held_notice = Some(text.clone());
        }
        let tell = (!silent && !awaited).then_some(text);
        Some(Ended { tell, stopped })
    }

    fn stop_agents(&mut self, now_ms: i64) -> Vec<String> {
        let open = self.agents.iter_mut().filter(|agent| is_open(agent.state));
        open.map(|agent| {
            stop(agent, now_ms);
            agent.agent_id.clone()
        })
        .collect()
    }

    /// The caller that waited has the result, so the parent is not told.
    pub fn take(&mut self, boot: &str, payload: &str, now_ms: i64) -> bool {
        let record = &mut self.record;
        if record.sync_wait_owner.as_deref() != Some(boot)
            || record.clear_generation > 0
            || self.held_notice.take().is_none()
        {
            return false;
        }
        record.end_wait();
        record.handoff_state = Handoff::SyncReturned;
        record.handoff_payload_json = Some(payload.to_owned());
        later(&mut record.updated_at_ms, now_ms);
        true
    }

    /// The caller in `boot` waits no more. Returns what to tell the parent now.
    pub fn release(&mut self, boot: &str, now_ms: i64) -> Option<String> {
        let tell = self.held_notice.take();
        let record = &mut self.record;
        if record
            .sync_wait_owner
            .as_deref()
            .is_none_or(|owner| owner == boot)
        {
            record.end_wait();
            if tell.is_some() {
                record.handoff_state = Handoff::AsyncEnqueued;
            }
            later(&mut record.updated_at_ms, now_ms);
        }
        tell
    }

    /// Whoever waited is gone, or waited too long. Returns what to tell the
    /// parent now.
    pub fn release_lost(&mut self, boot: &str, now_ms: i64) -> Option<String> {
        if self.record.is_awaited(boot, now_ms) {
            return None;
        }
        let tell = self.held_notice.take()?;
        self.record.end_wait();
        self.record.handoff_state = Handoff::AsyncEnqueued;
        later(&mut self.record.updated_at_ms, now_ms);
        Some(tell)
    }

    /// Somebody wants it to stop. `plan`: its session is in plan mode now.
    pub fn cancel(&mut self, plan: bool, now_ms: i64) -> bool {
        let record = &mut self.record;
        if !record.state.is_active() {
            return false;
        }
        record.state = State::Cancelling;
        record.plan_fence_pending |= plan;
        later(&mut record.updated_at_ms, now_ms);
        self.stop_agents(now_ms);
        true
    }

    /// The conversation of the parent was cleared.
    pub fn clear(&mut self, now_ms: i64) {
        let record = &mut self.record;
        record.clear_generation += 1;
        record.end_wait();
        if record.handoff_state == Handoff::Pending {
            record.handoff_state = Handoff::Suppressed;
        }
        if runs(record.state) {
            record.state = State::Cancelling;
        }
        later(&mut record.updated_at_ms, now_ms);
        self.held_notice = None;
        for agent in self.agents.iter_mut().filter(|agent| agent.is_held()) {
            agent.state = AgentState::Stopping;
            later(&mut agent.updated_at_ms, now_ms);
        }
    }

    /// Nothing of the script is left on its Machine.
    pub fn target_clean(&mut self, now_ms: i64) {
        let clean = self.agents_clean();
        let record = &mut self.record;
        record.target_cleanup_confirmed = true;
        record.cleanup_state = cleanup(record.state.is_terminal() && clean);
        later(&mut record.updated_at_ms, now_ms);
    }

    /// Its Machine has deleted what it kept of it.
    pub fn purged(&mut self, now_ms: i64) {
        self.record.target_purged = true;
        later(&mut self.record.updated_at_ms, now_ms);
    }

    pub fn reserve(&mut self, rpc: &str, kind: RpcKind, args_hash: &str, now_ms: i64) -> Reserve {
        if !runs(self.record.state) {
            return Reserve::WorkflowNotRunning;
        }
        if let Some(receipt) = self.receipts.get(rpc) {
            return if receipt.state == RpcState::Cancelled {
                Reserve::Cancelled
            } else if receipt.args_hash != args_hash {
                Reserve::Conflict
            } else {
                Reserve::Replay(receipt.clone())
            };
        }
        if self.receipt_count >= MAX_WORKFLOW_RECEIPTS {
            return Reserve::BudgetExceeded;
        }
        self.add(Receipt {
            workflow_id: self.record.workflow_id.clone(),
            rpc_id: rpc.into(),
            kind,
            args_hash: args_hash.into(),
            state: RpcState::Pending,
            response_json: None,
            agent_id: None,
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        });
        Reserve::Reserved
    }

    /// Why the request cannot get a turn of an agent.
    fn no_turn(&self, rpc: &str) -> Option<AgentAdmission> {
        if !runs(self.record.state) || self.record.plan_fence_pending {
            return Some(AgentAdmission::WorkflowNotRunning);
        }
        match self.receipts.get(rpc) {
            None => Some(AgentAdmission::ReceiptCancelled),
            Some(receipt) => match receipt.state {
                RpcState::Cancelled => Some(AgentAdmission::ReceiptCancelled),
                RpcState::Pending => None,
                _ => Some(AgentAdmission::ReceiptSettled(receipt.clone())),
            },
        }
    }

    fn bind(&mut self, rpc: &str, agent: &str, now_ms: i64) {
        if let Some(receipt) = self.receipts.get_mut(rpc) {
            receipt.agent_id = Some(agent.into());
            later(&mut receipt.updated_at_ms, now_ms);
        }
    }

    /// A new agent with its first turn. The account was checked before.
    pub fn admit_agent(&mut self, new: AdmitWorkflowAgentRun, room: Room) -> AgentAdmission {
        if let Some(refusal) = self.no_turn(&new.rpc_id) {
            return refusal;
        }
        if count(self.agents.len()) >= MAX_TOTAL_AGENTS_PER_WORKFLOW {
            return AgentAdmission::TotalAgentsLimitExceeded;
        }
        let open = self.agents.iter().filter(|agent| is_open(agent.state));
        if count(open.count()) >= MAX_RETAINED_HANDLES_PER_WORKFLOW {
            return AgentAdmission::RetainedHandleLimitExceeded;
        }
        if let Some(refusal) = self.too_many_turns() {
            return refusal;
        }
        match room.full {
            None => {}
            Some(MachineChildCapRejection::ActiveLimit) => {
                return AgentAdmission::RetryableCapacity {
                    reason: "machine_active_child_limit",
                };
            }
            Some(MachineChildCapRejection::TotalLimit) if room.progressing => {
                return AgentAdmission::RetryableCapacity {
                    reason: "machine_total_child_limit",
                };
            }
            Some(MachineChildCapRejection::TotalLimit) => {
                return AgentAdmission::PermanentCapacityExhausted;
            }
        }
        self.bind(&new.rpc_id, &new.agent_id, new.now_ms);
        let agent = new_agent(new);
        self.agents.push(agent.clone());
        AgentAdmission::Admitted(Box::new(agent))
    }

    fn too_many_turns(&self) -> Option<AgentAdmission> {
        (self.working() >= MAX_ACTIVE_TURNS_PER_WORKFLOW).then_some(
            AgentAdmission::RetryableCapacity {
                reason: "workflow_active_turn_limit",
            },
        )
    }

    /// One more turn of an agent that waits. The account was checked before.
    pub fn admit_turn(&mut self, new: AdmitWorkflowAgentTurn, full: bool) -> AgentAdmission {
        if let Some(refusal) = self.no_turn(&new.rpc_id) {
            return refusal;
        }
        let Some(agent) = self.agent(&new.agent_id) else {
            return AgentAdmission::AgentNotFound;
        };
        if agent.single_shot {
            return AgentAdmission::AgentSingleShot;
        }
        if agent.state != AgentState::Waiting {
            return AgentAdmission::AgentNotWaiting;
        }
        if agent.turn_count >= MAX_TURNS_PER_WORKFLOW_AGENT {
            return AgentAdmission::TurnLimitExceeded;
        }
        if let Some(refusal) = self.too_many_turns() {
            return refusal;
        }
        if full {
            return AgentAdmission::RetryableCapacity {
                reason: "machine_active_child_limit",
            };
        }
        self.bind(&new.rpc_id, &new.agent_id, new.now_ms);
        let Some(agent) = self.agent_mut(&new.agent_id) else {
            return AgentAdmission::AgentNotFound;
        };
        agent.state = AgentState::Running;
        agent.turn_count += 1;
        agent.active_turn_seq = agent.turn_count;
        agent.cancel_requested_turn_seq = None;
        agent.active_turn_token = Some(new.turn_token);
        agent.active_rpc_id = Some(new.rpc_id);
        agent.active_schema_rev += 1;
        agent.active_schema_json = new.schema_json;
        agent.active_dispatch_command_id = None;
        agent.active_dispatch_worker_epoch = None;
        agent.active_dispatch_floor_seq = 0;
        agent.active_prompt_echo_seq = None;
        agent.turn_finish_seq = None;
        agent.turn_finish_json = None;
        later(&mut agent.updated_at_ms, new.now_ms);
        AgentAdmission::Admitted(Box::new(agent.clone()))
    }

    /// The session of an agent is ready.
    pub fn agent_runs(
        &mut self,
        id: &str,
        turn: i32,
        workspace: Option<&str>,
        branch: Option<&str>,
        now_ms: i64,
    ) -> bool {
        let Some(agent) = self.agent_mut(id) else {
            return false;
        };
        if agent.active_turn_seq != turn || agent.state != AgentState::Starting {
            return false;
        }
        agent.state = AgentState::Running;
        if let Some(workspace) = workspace {
            workspace.clone_into(&mut agent.workspace_path);
        }
        if let Some(branch) = branch {
            agent.branch_name = Some(branch.into());
        }
        later(&mut agent.updated_at_ms, now_ms);
        true
    }

    /// The prompt of a turn may be sent now. `floor`: the last row of the
    /// transcript of the agent before it.
    pub fn dispatch(
        &mut self,
        id: &str,
        turn: i32,
        command: &str,
        epoch: Option<&str>,
        floor: i64,
        now_ms: i64,
    ) -> bool {
        let record = &self.record;
        if !runs(record.state) || record.plan_fence_pending || record.clear_generation != 0 {
            return false;
        }
        let Some(agent) = self.agent(id) else {
            return false;
        };
        let asked = agent
            .active_rpc_id
            .as_ref()
            .and_then(|rpc| self.receipts.get(rpc))
            .is_some_and(|receipt| receipt.state == RpcState::Pending);
        if !asked
            || agent.active_turn_seq != turn
            || !works(agent.state)
            || agent.cancel_requested_turn_seq == Some(turn)
        {
            return false;
        }
        let Some(agent) = self.agent_mut(id) else {
            return false;
        };
        agent.active_dispatch_command_id = Some(command.into());
        if let Some(epoch) = epoch {
            agent.active_dispatch_worker_epoch = Some(epoch.into());
        }
        agent.active_dispatch_floor_seq = floor;
        later(&mut agent.updated_at_ms, now_ms);
        true
    }

    /// The prompt is in the transcript of the agent.
    pub fn echo(&mut self, session: &str, seq: i64, now_ms: i64) -> bool {
        let mut agents = self.agents.iter_mut();
        let Some(agent) = agents.find(|agent| agent.session_id == session) else {
            return false;
        };
        if !works(agent.state)
            || agent.active_dispatch_command_id.is_none()
            || seq <= agent.active_dispatch_floor_seq
            || agent.active_prompt_echo_seq.is_some()
        {
            return false;
        }
        agent.active_prompt_echo_seq = Some(seq);
        later(&mut agent.updated_at_ms, now_ms);
        true
    }

    /// The agent gives the result of its turn. The size was checked before.
    pub fn finish(&mut self, finish: Finish) -> Finished {
        let Some(agent) = self.agent_mut(&finish.agent_id) else {
            return Finished::AgentNotRunning;
        };
        if !works(agent.state) {
            return Finished::AgentNotRunning;
        }
        let epoch = agent.active_dispatch_worker_epoch.as_deref();
        let is_commit = |sha: &str| sha.len() == 40 && sha.bytes().all(|b| b.is_ascii_hexdigit());
        if agent.active_turn_seq != finish.turn_seq
            || agent.active_turn_token.as_deref() != Some(finish.turn_token.as_str())
            || agent.active_dispatch_command_id.is_none()
            || epoch.is_some_and(|epoch| finish.worker_epoch.as_deref() != Some(epoch))
            || (agent.enable_write_tools && !finish.head_commit.as_deref().is_some_and(is_commit))
        {
            return Finished::InvalidTurnOrToken;
        }
        if agent.turn_finish_seq.is_some() {
            return Finished::AlreadyFinished;
        }
        agent.turn_finish_seq = Some(finish.turn_seq);
        agent.turn_finish_json = Some(finish.finish_json);
        if finish.head_commit.is_some() {
            agent.last_head_commit = finish.head_commit;
        }
        later(&mut agent.updated_at_ms, finish.now_ms);
        Finished::Recorded(Box::new(agent.clone()))
    }

    /// The turn of an agent is over.
    pub fn turn_end(&mut self, end: &TurnEnd) -> Option<TurnEnded> {
        let agent = self.agent(&end.agent_id)?;
        let rpc_id = agent.active_rpc_id.clone()?;
        if agent.active_turn_seq != end.expected_turn_seq
            || !(works(agent.state) || agent.state == AgentState::Stopping)
        {
            return None;
        }
        let receipt = self.receipts.get(&rpc_id);
        let ran = runs(self.record.state);
        let stopping = agent.state == AgentState::Stopping;
        let cancelled = agent.cancel_requested_turn_seq == Some(agent.active_turn_seq)
            || stopping
            || !ran
            || receipt.is_some_and(|receipt| receipt.state == RpcState::Cancelled);
        let (mut receipt_state, response_json, last_error) =
            classify_turn_end_outcome(agent, cancelled, end);
        if let Some(receipt) = self.receipts.get_mut(&rpc_id) {
            if receipt.state == RpcState::Pending {
                receipt.state = receipt_state;
                receipt.response_json.clone_from(&response_json);
                later(&mut receipt.updated_at_ms, end.now_ms);
            } else {
                receipt_state = receipt.state;
            }
        }
        let agent = self.agent_mut(&end.agent_id)?;
        agent.state = if agent.single_shot || !ran || stopping {
            AgentState::Stopping
        } else {
            AgentState::Waiting
        };
        agent.active_turn_token = None;
        agent.active_rpc_id = None;
        agent.cancel_requested_turn_seq = None;
        if last_error.is_some() {
            agent.last_error = last_error;
        }
        later(&mut agent.updated_at_ms, end.now_ms);
        Some(TurnEnded {
            agent: agent.clone(),
            rpc_id,
            receipt_state,
            response_json,
        })
    }

    /// The script does not want the answer of a request any more, also of one
    /// that it has not made yet.
    pub fn cancel_rpc(&mut self, rpc: &str, now_ms: i64) -> RpcCancel {
        let mut out = RpcCancel {
            cancelled: true,
            already_settled: None,
            affected_agent: None,
        };
        let Some(receipt) = self.receipts.get_mut(rpc) else {
            self.add(Receipt {
                workflow_id: self.record.workflow_id.clone(),
                rpc_id: rpc.into(),
                kind: RpcKind::CancelTombstone,
                args_hash: "cancel_tombstone".into(),
                state: RpcState::Cancelled,
                response_json: None,
                agent_id: None,
                created_at_ms: now_ms,
                updated_at_ms: now_ms,
            });
            return out;
        };
        if receipt.state != RpcState::Pending {
            out.cancelled = receipt.state == RpcState::Cancelled;
            out.already_settled = Some(receipt.state);
            return out;
        }
        receipt.state = RpcState::Cancelled;
        later(&mut receipt.updated_at_ms, now_ms);
        let agent = receipt.agent_id.clone();
        if let Some(agent) = agent.and_then(|id| self.agent_mut(&id)) {
            if agent.single_shot {
                stop(agent, now_ms);
            } else {
                if agent.active_rpc_id.as_deref() == Some(rpc) {
                    agent.cancel_requested_turn_seq = Some(agent.active_turn_seq);
                }
                later(&mut agent.updated_at_ms, now_ms);
            }
            out.affected_agent = Some(agent.clone());
        }
        out
    }

    /// The script needs an agent no more.
    pub fn close(&mut self, id: &str, rpc: &str, args_hash: &str, now_ms: i64) -> Close {
        if let Some(receipt) = self.receipts.get(rpc) {
            if receipt.args_hash != args_hash && receipt.state != RpcState::Cancelled {
                return Close::Conflict;
            }
            return Close::Replay(receipt.clone());
        }
        let Some(agent) = self.agent_mut(id) else {
            return Close::AgentNotFound;
        };
        stop(agent, now_ms);
        let closed = Close::Closed(Box::new(agent.clone()));
        let response = serde_json::json!({ "closed": true, "agent_id": id });
        self.add(Receipt {
            workflow_id: self.record.workflow_id.clone(),
            rpc_id: rpc.into(),
            kind: RpcKind::AgentClose,
            args_hash: args_hash.into(),
            state: RpcState::Completed,
            response_json: Some(response.to_string()),
            agent_id: Some(id.into()),
            created_at_ms: now_ms,
            updated_at_ms: now_ms,
        });
        closed
    }

    /// Some of what an agent used is gone. `None`: no such agent. Otherwise,
    /// whether that was the last of the whole workflow.
    pub fn agent_clean(
        &mut self,
        id: &str,
        gone: Gone,
        error: Option<&str>,
        now_ms: i64,
    ) -> Option<bool> {
        let agent = self.agent_mut(id)?;
        agent.runtime_cleanup_confirmed |= gone.runtime;
        agent.target_cleanup_confirmed |= gone.target;
        agent.session_soft_deleted |= gone.session;
        let all = agent.runtime_cleanup_confirmed
            && agent.target_cleanup_confirmed
            && agent.session_soft_deleted;
        if let Some(error) = error {
            if agent.state != AgentState::Killed {
                agent.state = AgentState::Failed;
            }
            agent.last_error = Some(sanitize_store_text(error, WORKFLOW_ERROR_MAX_BYTES));
        }
        if all && agent.state == AgentState::Stopping {
            agent.state = AgentState::Killed;
        }
        agent.cleanup_state = cleanup(all);
        if all {
            agent.closed_at_ms.get_or_insert(now_ms);
        }
        later(&mut agent.updated_at_ms, now_ms);
        let record = &self.record;
        let last = all
            && record.cleanup_state != Cleanup::Confirmed
            && record.target_cleanup_confirmed
            && record.state.is_terminal()
            && self.agents_clean();
        if last {
            self.record.cleanup_state = Cleanup::Confirmed;
            later(&mut self.record.updated_at_ms, now_ms);
        }
        Some(last)
    }

    /// Requests from before `older_than_ms` that never got to an agent.
    pub fn fail_lost(&mut self, older_than_ms: i64, now_ms: i64) -> u64 {
        let text = "workflow RPC did not attach to an active child turn before Controller restart";
        let busy = |agent: &&Agent| works(agent.state) || agent.state == AgentState::Stopping;
        let held: Vec<_> = (self.agents.iter().filter(busy))
            .filter_map(|agent| agent.active_rpc_id.clone())
            .collect();
        let mut failed = 0;
        for receipt in self.receipts.values_mut() {
            if receipt.state == RpcState::Pending
                && receipt.updated_at_ms < older_than_ms
                && !held.contains(&receipt.rpc_id)
            {
                fail(receipt, "rpc_orphaned", text, now_ms);
                failed += 1;
            }
        }
        failed
    }

    pub fn fail_rpc(&mut self, rpc: &str, code: &str, message: &str, now_ms: i64) -> bool {
        let pending = |receipt: &&mut Receipt| receipt.state == RpcState::Pending;
        let Some(receipt) = self.receipts.get_mut(rpc).filter(pending) else {
            return false;
        };
        fail(receipt, code, message, now_ms);
        true
    }
}

/// What is gone of an agent.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Gone {
    /// Its worker.
    pub runtime: bool,
    /// Its workspace on the Machine of the script.
    pub target: bool,
    /// Its session.
    pub session: bool,
}

fn fail(receipt: &mut Receipt, code: &str, message: &str, now_ms: i64) {
    receipt.state = RpcState::Failed;
    receipt.response_json = Some(build_turn_error_response_json(code, message));
    later(&mut receipt.updated_at_ms, now_ms);
}

fn new_agent(new: AdmitWorkflowAgentRun) -> Agent {
    let short = |text: Option<String>, max| text.map(|text| sanitize_store_text(&text, max));
    Agent {
        agent_id: new.agent_id,
        workflow_id: new.workflow_id,
        parent_session_id: new.parent_session_id,
        session_id: new.session_id,
        owner_user_id: new.owner_user_id,
        provider_account_id: new.provider_account_id,
        runtime_machine_id: new.runtime_machine_id,
        target_machine_id: new.target_machine_id,
        create_rpc_id: new.create_rpc_id,
        phase_name: short(new.phase_name, 256),
        role: short(new.role, 256),
        type_name: new.type_name,
        workspace_mode: new.workspace_mode,
        workspace_path: new.workspace_path,
        branch_name: new.branch_name,
        last_head_commit: None,
        model: new.model,
        enable_write_tools: new.enable_write_tools,
        enable_mcp_tools: new.enable_mcp_tools,
        system_prompt: short(new.system_prompt, 64 * 1024),
        single_shot: new.single_shot,
        state: AgentState::Starting,
        runtime_cleanup_confirmed: false,
        target_cleanup_confirmed: false,
        session_soft_deleted: false,
        cleanup_state: Cleanup::Unconfirmed,
        turn_count: 1,
        active_turn_seq: 1,
        cancel_requested_turn_seq: None,
        active_turn_token: Some(new.turn_token),
        active_rpc_id: Some(new.rpc_id),
        active_schema_rev: 1,
        active_schema_json: new.schema_json,
        active_dispatch_command_id: None,
        active_dispatch_worker_epoch: None,
        active_dispatch_floor_seq: 0,
        active_prompt_echo_seq: None,
        turn_finish_seq: None,
        turn_finish_json: None,
        last_error: None,
        created_at_ms: new.now_ms,
        updated_at_ms: new.now_ms,
        closed_at_ms: None,
    }
}

#[cfg(test)]
#[path = "rules_tests.rs"]
mod tests;
