//! What the host may tell the actor `workflow:<id>`, and what it hears. The actor is
//! in the server; the Store needs the words to reach it once the workflows moved.
use serde::{Deserialize, Serialize};

use super::{
    ledger::Touches,
    rules::{Gone, Load},
    types::{
        AdmitWorkflow, AdmitWorkflowAgentRun, AdmitWorkflowAgentTurn, RecordWorkflowAgentFinish,
        RecordWorkflowEvent, SettleWorkflowAgentTurnEnd, SettleWorkflowTerminal, WorkflowRpcKind,
        WorkflowRpcState,
    },
};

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

impl Step {
    /// What of the workflow it needs to see.
    #[must_use]
    pub fn touches(&self) -> Touches<'_> {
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
