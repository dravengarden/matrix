//! The actor `workflow:<id>` (Stage 9 of `chg-n24pzc-hub-sunset`). It keeps one
//! workflow with its agents. Nothing outside tests adds it to a Home yet.
//!
//! The host runs the script and the agents, as it does today, and says here what
//! happened. The actor has no effects and no wakes, so it can never prompt or
//! start anything. It allows the start of the script once, and the prompt of each
//! turn once. Its end goes to `notices:<parent>`, which tells the parent once.
use anyhow::{Context as _, Result, bail, ensure};
use serde::{Deserialize, Serialize};

use crate::actor_ledger::Connection;
use crate::actor_runtime::{ActorCall, ActorInput, Decision, Delivered, RustActor};
use crate::matrix_session_rules::work::{Command as ToSession, NoticeSource, Work, WorkKind};
use crate::server::notice_actor::{self, Message};
use crate::store::workflows::{
    ledger::{self as rows, Entry, Touches, WorkflowTables},
    rules::{Counts, Full, Gone, Load, Room, admitted, over_limit},
    types::{
        AdmitWorkflow, AdmitWorkflowAgentOutcome as AgentAdmission, AdmitWorkflowAgentRun,
        AdmitWorkflowAgentTurn, RecordWorkflowAgentFinish,
        RecordWorkflowAgentFinishOutcome as Finished, RecordWorkflowEvent,
        RecordWorkflowEventOutcome as EventOutcome, RpcReserveOutcome as Reserve,
        SettleWorkflowAgentTurnEnd, SettleWorkflowTerminal, WorkflowAgentCloseOutcome as Close,
        WorkflowEventRecord, WorkflowRecord, WorkflowRpcKind, WorkflowRpcState, WorkflowState,
        completion_id_for_workflow,
    },
};

pub const PREFIX: &str = "workflow:";

/// What the host says, and when it happened. A time inside a step does not count.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Command {
    pub at_ms: i64,
    pub step: Step,
}

#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Step {
    /// Record it. The parent has granted a lease, and the account may be used.
    /// Nothing starts.
    Begin {
        new: Box<AdmitWorkflow>,
        /// As the lease says.
        clear_generation: u64,
    },
    /// May the Machine be asked to start it now? Only the first answer is yes.
    Ask,
    /// The Machine runs it.
    Runs { incarnation: String },
    /// The script says something.
    Event { new: Box<RecordWorkflowEvent> },
    /// It is over.
    End { end: Box<SettleWorkflowTerminal> },
    /// The caller that waited in this process has the result.
    Take { boot: String, payload: String },
    /// That caller waits no more.
    Release { boot: String },
    /// This is another process, or the caller waited too long.
    ReleaseLost { boot: String },
    /// Somebody wants it to stop. `plan`: its session is in plan mode now.
    Cancel { plan: bool },
    /// The conversation of the parent was cleared.
    Cleared,
    /// Nothing of the script is left on its Machine.
    TargetClean,
    /// Its Machine has forgotten it.
    Purged,
    /// Remember a request of the script before it is worked on.
    Reserve {
        rpc: String,
        kind: WorkflowRpcKind,
        args_hash: String,
    },
    /// A new agent with its first turn. The account may be used. `others`:
    /// children on the same Machine that are not agents of workflows.
    AddAgent {
        new: Box<AdmitWorkflowAgentRun>,
        others: Load,
    },
    /// One more turn of an agent.
    AddTurn {
        new: Box<AdmitWorkflowAgentTurn>,
        others: Load,
    },
    /// The session of an agent is ready.
    AgentRuns {
        agent: String,
        turn: i32,
        workspace: Option<String>,
        branch: Option<String>,
    },
    /// May this turn be prompted now? Only the first answer is yes. `floor`: the
    /// last row of the transcript of the agent.
    Dispatch {
        agent: String,
        turn: i32,
        command: String,
        epoch: Option<String>,
        floor: i64,
    },
    /// The prompt is in the transcript of the agent.
    Echo { session: String, seq: i64 },
    /// The agent gives the result of its turn.
    Finish {
        finish: Box<RecordWorkflowAgentFinish>,
    },
    /// The turn of an agent is over.
    TurnEnd {
        end: Box<SettleWorkflowAgentTurnEnd>,
    },
    /// The script does not want this answer any more.
    CancelRpc { rpc: String },
    /// The script needs an agent no more.
    CloseAgent {
        agent: String,
        rpc: String,
        args_hash: String,
    },
    /// Some of what an agent used is gone.
    AgentClean {
        agent: String,
        gone: Gone,
        error: Option<String>,
    },
    /// Requests from before this that never got to an agent.
    FailLost { older_than_ms: i64 },
    /// A request cannot be answered.
    FailRpc {
        rpc: String,
        code: String,
        message: String,
    },
    /// The parent was purged.
    Forget,
}

/// Only IDs: the caller reads the rest from the rows.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "type", rename_all = "snake_case")]
pub enum Reply {
    /// The first workflow of the same operation, if there was one.
    Workflow {
        workflow: String,
        first: bool,
    },
    /// It was done, or may be done.
    Yes,
    /// It does not fit what is known, and changed nothing.
    No,
    /// It is over now, and these agents work no more.
    Ended {
        stopped: Vec<String>,
    },
    Event {
        seq: i64,
    },
    Agent {
        agent: String,
    },
    /// The request was answered before. The answer is in its receipt.
    Replay,
    TurnEnd {
        rpc: String,
        state: WorkflowRpcState,
    },
    Cancelled {
        cancelled: bool,
        settled: Option<WorkflowRpcState>,
        agent: Option<String>,
    },
    /// Whether that was the last of the whole workflow.
    Clean {
        last: bool,
    },
    Failed {
        requests: u64,
    },
    Refused {
        code: String,
        /// There may be room later.
        again: bool,
    },
    /// There is no such workflow or agent.
    Unknown,
}

pub struct WorkflowActor;

pub enum Facts {
    Begin {
        same: Option<Box<WorkflowRecord>>,
        counts: Counts,
    },
    One {
        entry: Option<Box<Entry>>,
        /// The agents of all workflows on the Machine that is asked for.
        load: Load,
    },
}

type Decided = Decision<(), Reply>;

impl RustActor for WorkflowActor {
    const COMPONENT: &'static str = "workflows";
    const PREFIX: &'static str = PREFIX;
    /// All of it is in the rows.
    type State = ();
    type Command = Command;
    type Facts = Facts;
    type Reply = Reply;

    fn facts(
        &self,
        db: &Connection,
        call: ActorCall<'_>,
        input: &ActorInput<Command>,
    ) -> Result<Facts> {
        let id = id(call)?;
        let ActorInput::Command(Command { step, .. }) = input else {
            return Ok(Facts::One {
                entry: None,
                load: Load::default(),
            });
        };
        if let Step::Begin { new, .. } = step {
            let same = rows::by_operation(db, &new.parent_session_id, &new.operation_id)?;
            return Ok(Facts::Begin {
                same: same.map(Box::new),
                counts: rows::counts(db, &new.parent_session_id, &new.target_machine_id)?,
            });
        }
        let load = match step {
            Step::AddAgent { new, .. } => rows::load(db, &new.runtime_machine_id)?,
            Step::AddTurn { new, .. } => rows::load(db, &new.runtime_machine_id)?,
            _ => Load::default(),
        };
        Ok(Facts::One {
            entry: rows::one(db, id, step.touches())?.map(Box::new),
            load,
        })
    }

    fn apply(
        &self,
        call: ActorCall<'_>,
        _: Option<()>,
        input: ActorInput<Command>,
        facts: Facts,
    ) -> Result<Decided> {
        let id = id(call)?;
        let Command { at_ms, step } = match input {
            ActorInput::Command(command) => command,
            // The session is gone, and so is whoever wanted to know.
            ActorInput::Delivered(Delivered::Undelivered { .. }) => {
                return Ok(Decision::keep(Reply::Unknown));
            }
            ActorInput::Delivered(_) => bail!("nobody but the host tells a workflow anything"),
        };
        let (step, entry, load) = match (step, facts) {
            (
                Step::Begin {
                    mut new,
                    clear_generation,
                },
                Facts::Begin { same, counts },
            ) => {
                ensure!(new.workflow_id == id, "another workflow");
                new.now_ms = at_ms;
                return Ok(begin(*new, clear_generation, same.as_deref(), counts));
            }
            (_, Facts::One { entry: None, .. }) => return Ok(Decision::keep(Reply::Unknown)),
            (
                step,
                Facts::One {
                    entry: Some(entry),
                    load,
                },
            ) => (step, *entry, load),
            _ => bail!("wrong facts"),
        };
        if matches!(step, Step::Forget) {
            ensure!(!entry.run.record.is_held(), "the workflow is not over");
            let id = id.to_owned();
            let mut out = Decision::keep(Reply::Unknown);
            out.rows = Some(Box::new(move |home, _| {
                home.core::<WorkflowTables, _>(|tx| rows::forget(tx, &id))
            }));
            return Ok(out);
        }
        let mut turn = Turn {
            at_ms,
            before: entry.clone(),
            entry,
            event: None,
            room: None,
            tell: None,
        };
        let reply = match step {
            step @ (Step::Reserve { .. }
            | Step::AddAgent { .. }
            | Step::AddTurn { .. }
            | Step::AgentRuns { .. }
            | Step::Dispatch { .. }
            | Step::Echo { .. }
            | Step::Finish { .. }
            | Step::TurnEnd { .. }
            | Step::CancelRpc { .. }
            | Step::CloseAgent { .. }
            | Step::AgentClean { .. }) => turn.agents(step, load)?,
            step => turn.workflow(step)?,
        };
        turn.end(reply)
    }
}

impl Step {
    fn touches(&self) -> Touches<'_> {
        match self {
            Self::Event { new } => Touches::One(&new.rpc_id),
            Self::AddAgent { new, .. } => Touches::One(&new.rpc_id),
            Self::AddTurn { new, .. } => Touches::One(&new.rpc_id),
            Self::Reserve { rpc, .. }
            | Self::CancelRpc { rpc }
            | Self::CloseAgent { rpc, .. }
            | Self::FailRpc { rpc, .. } => Touches::One(rpc),
            Self::FailLost { .. } => Touches::Pending,
            _ => Touches::None,
        }
    }
}

fn id(call: ActorCall<'_>) -> Result<&str> {
    let id = call.actor.strip_prefix(PREFIX);
    id.filter(|id| !id.is_empty()).context("not a workflow")
}

fn refused(code: &str, again: bool) -> Reply {
    Reply::Refused {
        code: code.into(),
        again,
    }
}

const fn yes(done: bool) -> Reply {
    if done { Reply::Yes } else { Reply::No }
}

fn begin(
    new: AdmitWorkflow,
    clear_generation: u64,
    same: Option<&WorkflowRecord>,
    counts: Counts,
) -> Decided {
    if let Some(first) = same {
        return Decision::keep(if first.args_hash == new.args_hash {
            Reply::Workflow {
                workflow: first.workflow_id.clone(),
                first: false,
            }
        } else {
            refused("operation_conflict", false)
        });
    }
    match over_limit(counts) {
        Some(Full::Session) => {
            return Decision::keep(refused("session_workflow_limit", true));
        }
        Some(Full::Machine) => {
            return Decision::keep(refused("machine_workflow_limit", true));
        }
        None => {}
    }
    let mut out = Decision::keep(Reply::Workflow {
        workflow: new.workflow_id.clone(),
        first: true,
    });
    let entry = Entry {
        run: admitted(new),
        asked: false,
        told: false,
        clear_generation,
    };
    out.rows = Some(Box::new(move |home, _| {
        home.core::<WorkflowTables, _>(|tx| rows::begin(tx, &entry))
    }));
    out
}

struct Turn {
    at_ms: i64,
    before: Entry,
    entry: Entry,
    event: Option<WorkflowEventRecord>,
    /// One more child works on this Machine, beside the others there. `true`: it
    /// is a new one.
    room: Option<(String, Load, bool)>,
    /// What the parent hears of the end.
    tell: Option<String>,
}

impl Turn {
    fn workflow(&mut self, step: Step) -> Result<Reply> {
        let at_ms = self.at_ms;
        let run = &mut self.entry.run;
        Ok(match step {
            Step::Ask => {
                let may = !self.entry.asked && run.record.state == WorkflowState::Starting;
                self.entry.asked |= may;
                yes(may)
            }
            Step::Runs { incarnation } => yes(run.run(&incarnation, at_ms)),
            Step::Event { mut new } => {
                new.now_ms = at_ms;
                match run.event(*new) {
                    EventOutcome::Recorded(event) => {
                        let seq = event.seq;
                        self.event = Some(event);
                        Reply::Event { seq }
                    }
                    EventOutcome::Replay(_) => Reply::Replay,
                    EventOutcome::BudgetExceeded => refused("budget_exceeded", false),
                    EventOutcome::Cancelled => refused("cancelled", false),
                    EventOutcome::Conflict => refused("conflict", false),
                    EventOutcome::WorkflowNotRunning => refused("workflow_not_running", false),
                }
            }
            Step::End { mut end } => {
                ensure!(end.terminal_state.is_terminal(), "this is not an end");
                end.now_ms = at_ms;
                match run.end(*end, false) {
                    Some(ended) => {
                        self.tell = ended.tell;
                        Reply::Ended {
                            stopped: ended.stopped,
                        }
                    }
                    None => Reply::No,
                }
            }
            Step::Take { boot, payload } => yes(run.take(&boot, &payload, at_ms)),
            Step::Release { boot } => {
                self.tell = run.release(&boot, at_ms);
                yes(self.tell.is_some())
            }
            Step::ReleaseLost { boot } => {
                self.tell = run.release_lost(&boot, at_ms);
                yes(self.tell.is_some())
            }
            Step::Cancel { plan } => yes(run.cancel(plan, at_ms)),
            Step::Cleared => {
                run.clear(at_ms);
                Reply::Yes
            }
            Step::TargetClean => {
                run.target_clean(at_ms);
                Reply::Yes
            }
            Step::Purged => {
                run.purged(at_ms);
                Reply::Yes
            }
            Step::FailLost { older_than_ms } => Reply::Failed {
                requests: run.fail_lost(older_than_ms, at_ms),
            },
            Step::FailRpc { rpc, code, message } => yes(run.fail_rpc(&rpc, &code, &message, at_ms)),
            _ => bail!("not about a workflow"),
        })
    }

    fn agents(&mut self, step: Step, load: Load) -> Result<Reply> {
        let at_ms = self.at_ms;
        let run = &mut self.entry.run;
        Ok(match step {
            Step::Reserve {
                rpc,
                kind,
                args_hash,
            } => match run.reserve(&rpc, kind, &args_hash, at_ms) {
                Reserve::Reserved => Reply::Yes,
                Reserve::Replay(_) => Reply::Replay,
                Reserve::BudgetExceeded => refused("budget_exceeded", false),
                Reserve::Cancelled => refused("cancelled", false),
                Reserve::Conflict => refused("conflict", false),
                Reserve::WorkflowNotRunning => refused("workflow_not_running", false),
            },
            step @ (Step::AddAgent { .. } | Step::AddTurn { .. }) => self.add(step, load)?,
            Step::AgentRuns {
                agent,
                turn,
                workspace,
                branch,
            } => yes(run.agent_runs(&agent, turn, workspace.as_deref(), branch.as_deref(), at_ms)),
            Step::Dispatch {
                agent,
                turn,
                command,
                epoch,
                floor,
            } => {
                // The prompt may have left with the first answer.
                let first = (run.agent(&agent))
                    .is_some_and(|agent| agent.active_dispatch_command_id.is_none());
                yes(first && run.dispatch(&agent, turn, &command, epoch.as_deref(), floor, at_ms))
            }
            Step::Echo { session, seq } => yes(run.echo(&session, seq, at_ms)),
            Step::Finish { mut finish } => {
                finish.now_ms = at_ms;
                match run.finish(*finish) {
                    Finished::Recorded(_) => Reply::Yes,
                    Finished::AlreadyFinished => refused("already_finished", false),
                    Finished::InvalidTurnOrToken => refused("invalid_turn_or_token", false),
                    Finished::AgentNotRunning => refused("agent_not_running", false),
                }
            }
            Step::TurnEnd { mut end } => {
                end.now_ms = at_ms;
                run.turn_end(&end)
                    .map_or(Reply::No, |ended| Reply::TurnEnd {
                        rpc: ended.rpc_id,
                        state: ended.receipt_state,
                    })
            }
            Step::CancelRpc { rpc } => {
                let out = run.cancel_rpc(&rpc, at_ms);
                Reply::Cancelled {
                    cancelled: out.cancelled,
                    settled: out.already_settled,
                    agent: out.affected_agent.map(|agent| agent.agent_id),
                }
            }
            Step::CloseAgent {
                agent,
                rpc,
                args_hash,
            } => match run.close(&agent, &rpc, &args_hash, at_ms) {
                Close::Closed(_) => Reply::Yes,
                Close::Replay(_) => Reply::Replay,
                Close::Conflict => refused("conflict", false),
                Close::AgentNotFound => Reply::Unknown,
            },
            Step::AgentClean { agent, gone, error } => {
                let last = run.agent_clean(&agent, gone, error.as_deref(), at_ms);
                last.map_or(Reply::Unknown, |last| Reply::Clean { last })
            }
            _ => bail!("not about an agent"),
        })
    }

    fn add(&mut self, step: Step, load: Load) -> Result<Reply> {
        let run = &mut self.entry.run;
        let (answer, room) = match step {
            Step::AddAgent { mut new, others } => {
                let parent = &run.record.parent_session_id;
                ensure!(new.parent_session_id == *parent, "another parent");
                new.now_ms = self.at_ms;
                let machine = new.runtime_machine_id.clone();
                let room = load.room(others, true);
                (run.admit_agent(*new, room), (machine, others, true))
            }
            Step::AddTurn { mut new, others } => {
                new.now_ms = self.at_ms;
                let machine = new.runtime_machine_id.clone();
                let Room { full, .. } = load.room(others, false);
                let answer = run.admit_turn(*new, full.is_some());
                (answer, (machine, others, false))
            }
            _ => bail!("not a turn"),
        };
        Ok(match answer {
            AgentAdmission::Admitted(agent) => {
                self.room = Some(room);
                Reply::Agent {
                    agent: agent.agent_id,
                }
            }
            AgentAdmission::ReceiptSettled(_) => Reply::Replay,
            AgentAdmission::AgentNotFound => Reply::Unknown,
            AgentAdmission::RetryableCapacity { reason } => refused(reason, true),
            AgentAdmission::WorkflowNotRunning => refused("workflow_not_running", false),
            AgentAdmission::ReceiptCancelled => refused("cancelled", false),
            AgentAdmission::AccountStopped => refused("account_stopped", false),
            AgentAdmission::AgentNotWaiting => refused("agent_not_waiting", false),
            AgentAdmission::AgentSingleShot => refused("agent_single_shot", false),
            AgentAdmission::TurnLimitExceeded => refused("turn_limit", false),
            AgentAdmission::TotalAgentsLimitExceeded => refused("total_agents_limit", false),
            AgentAdmission::RetainedHandleLimitExceeded => refused("retained_handle_limit", false),
            AgentAdmission::PermanentCapacityExhausted => {
                refused("machine_total_child_limit", false)
            }
        })
    }

    /// The parent hears of the end once. Its lease ends with the last cleanup.
    fn end(self, reply: Reply) -> Result<Decided> {
        let Self {
            before,
            mut entry,
            event,
            room,
            tell,
            ..
        } = self;
        let mut out = Decision::keep(reply);
        let (was, record) = (&before.run.record, &entry.run.record);
        let parent = record.parent_session_id.clone();
        let work = Work {
            kind: WorkKind::Workflow,
            id: record.workflow_id.clone(),
        };
        let let_go = was.is_held() && !record.is_held();
        let mut say = |command: ToSession| -> Result<()> {
            let message = Message {
                operation: command.operation_id(&parent),
                command,
            };
            let to = format!("session:{parent}");
            out.messages.push((to, serde_json::to_value(message)?));
            Ok(())
        };
        if let_go && tell.is_none() {
            say(ToSession::End { work: work.clone() })?;
        } else if was.state.is_active() && record.state.is_terminal() && record.is_held() {
            say(ToSession::Cleanup { work: work.clone() })?;
        }
        if let Some(text) = tell {
            ensure!(!entry.told, "the parent has heard of it");
            let tell = notice_actor::Command::Tell {
                notice: completion_id_for_workflow(&record.workflow_id),
                subject: record.workflow_id.clone(),
                text,
                source: NoticeSource::Workflow,
                clear_generation: entry.clear_generation,
                ends: let_go.then_some(work),
            };
            let to = format!("{}{parent}", notice_actor::PREFIX);
            out.messages.push((to, serde_json::to_value(tell)?));
            entry.told = true;
        }
        if entry != before {
            out.rows = Some(Box::new(move |home, _| {
                home.core::<WorkflowTables, _>(|tx| {
                    rows::update(tx, &before, &entry, event.as_ref())?;
                    match &room {
                        Some((machine, others, new)) => {
                            rows::within_room(tx, machine, *others, *new)
                        }
                        None => Ok(()),
                    }
                })
            }));
        }
        Ok(out)
    }
}

/// What `workflow:<id>` may say to the notices of a session: only about its own
/// end.
pub fn may_say(from: &str, command: &notice_actor::Command) -> bool {
    let Some(id) = from.strip_prefix(PREFIX) else {
        return false;
    };
    match command {
        notice_actor::Command::Tell {
            notice, subject, ..
        } => subject == id && *notice == completion_id_for_workflow(id),
        _ => false,
    }
}
