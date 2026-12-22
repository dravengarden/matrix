//! The swarm Pack's actor state, and the API's view of it.
use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use super::{COORDINATOR, Caller, Result, SwarmError, Workers};
use crate::store::subagents::SubagentState;

#[derive(Deserialize)]
pub struct SwarmState {
    pub swarm_id: String,
    title: String,
    state: String,
    plan: Value,
    next_seq: i64,
    prompts: i64,
    pub members: Vec<Member>,
    pub tasks: Vec<Task>,
    pub messages: Vec<Message>,
    cursors: BTreeMap<String, BTreeMap<String, i64>>,
    pub results: Vec<OpResult>,
    created_at_ms: i64,
    updated_at_ms: i64,
    closed_at_ms: Option<i64>,
}

#[derive(Deserialize)]
pub struct Agent {
    provider: String,
    preset: Option<String>,
    model: Option<String>,
}

#[derive(Deserialize)]
pub struct Member {
    pub member_id: String,
    pub name: String,
    pub channel: String,
    agent: Agent,
    workspace: String,
    write: bool,
    mcp: bool,
    pub status: String,
    pub held: bool,
    pub worker_id: Option<String>,
    pub session_id: Option<String>,
    error: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Deserialize, Serialize)]
pub struct Task {
    pub task_id: String,
    channel: String,
    title: String,
    body: String,
    status: String,
    claimed_by_id: Option<String>,
    claimed_by_name: Option<String>,
    result_summary: Option<String>,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Deserialize, Serialize)]
pub struct Message {
    pub seq: i64,
    pub channel: String,
    #[serde(rename(serialize = "sender_participant_id"))]
    sender_id: String,
    sender_name: String,
    sender_kind: String,
    body: String,
    mentions: Vec<String>,
    created_at_ms: i64,
}

/// What an operation did. Absent once the actor has forgotten it.
#[derive(Clone, Default, Deserialize)]
#[serde(default)]
pub struct OpResult {
    pub op: String,
    pub action: String,
    pub error: Option<String>,
    pub members: Vec<String>,
    pub task_id: Option<String>,
    pub seq: Option<i64>,
}

/// The API's error for a refusal code of the Pack.
pub fn refusal(code: &str) -> SwarmError {
    let (code, message) = match code {
        "swarm_not_active" => ("swarm_not_active", "swarm is not active"),
        "swarm_total_limit" => ("swarm_total_limit", "this swarm has too many members"),
        "swarm_prompt_limit" => ("swarm_prompt_limit", "this swarm used up its prompts"),
        "swarm_task_limit" => ("swarm_task_limit", "this swarm has too many tasks"),
        "swarm_too_large" => ("swarm_too_large", "this swarm holds too much text"),
        "name_conflict" => ("name_conflict", "a live member already has this name"),
        "member_not_found" => ("member_not_found", "swarm member not found"),
        "task_not_found" => ("task_not_found", "swarm task not found"),
        "task_not_in_progress" => ("task_not_in_progress", "claim the task first"),
        "task_not_claimed_by_caller" => (
            "task_not_claimed_by_caller",
            "another participant claimed this task",
        ),
        _ => ("swarm_refused", "the swarm refused this change"),
    };
    SwarmError::new(code, message)
}

fn with_swarm(record: &impl Serialize, swarm_id: &str) -> Value {
    let mut value = serde_json::to_value(record).unwrap_or_default();
    value["swarm_id"] = json!(swarm_id);
    value
}

impl Task {
    pub fn view(&self, swarm_id: &str) -> Value {
        with_swarm(self, swarm_id)
    }
}

impl Message {
    pub fn view(&self, swarm_id: &str) -> Value {
        with_swarm(self, swarm_id)
    }
}

impl Member {
    /// Whether the swarm still wants its worker.
    pub fn live(&self) -> bool {
        matches!(self.status.as_str(), "starting" | "running")
    }

    /// The actor knows what it asked for; the worker's own record knows what
    /// it is doing.
    pub fn view(&self, swarm_id: &str, workers: &Workers) -> Value {
        let worker = self.worker_id.as_ref().and_then(|id| workers.get(id));
        let state = match (self.status.as_str(), worker.map(|worker| worker.state)) {
            ("failed", _) | (_, Some(SubagentState::Failed)) => "failed",
            (_, Some(SubagentState::Killed)) | ("stopped", None) => "killed",
            ("stopped", _) | (_, Some(SubagentState::Stopping)) => "stopping",
            (_, Some(SubagentState::Idle)) => "waiting",
            (_, Some(SubagentState::Running)) => "working",
            _ => "starting",
        };
        json!({
            "member_id": self.member_id, "swarm_id": swarm_id, "name": self.name,
            "session_id": self.session_id, "subagent_id": self.worker_id,
            "provider": self.agent.provider, "preset": self.agent.preset, "model": self.agent.model,
            "workspace_mode": self.workspace,
            "workspace_path": worker.map(|worker| &worker.workspace_path),
            "branch_name": worker.and_then(|worker| worker.branch_name.as_ref()),
            "enable_write_tools": self.write, "enable_mcp_tools": self.mcp,
            "channels": [self.channel], "state": state, "held": self.held,
            "turn_count": worker.map_or(0, |worker| worker.turn_count),
            "last_error": self.error.as_ref()
                .or_else(|| worker.and_then(|worker| worker.last_error.as_ref())),
            "created_at_ms": self.created_at_ms, "updated_at_ms": self.updated_at_ms,
        })
    }

    /// What one member may know about another.
    fn peer_view(&self, swarm_id: &str, workers: &Workers) -> Value {
        let mut view = self.view(swarm_id, workers);
        for private in [
            "session_id",
            "subagent_id",
            "workspace_path",
            "branch_name",
            "last_error",
        ] {
            view[private] = Value::Null;
        }
        view
    }
}

impl SwarmState {
    pub fn active(&self) -> bool {
        self.state == "active"
    }

    /// A member whose worker the swarm still wants.
    pub fn live(&self, member_id: &str) -> Option<&Member> {
        let mut members = self.members.iter();
        members.find(|member| member.member_id == member_id && member.live())
    }

    /// How far `participant` has read in `channel`.
    pub fn position(&self, participant: &str, channel: &str) -> i64 {
        let read = self.cursors.get(participant);
        read.and_then(|read| read.get(channel))
            .copied()
            .unwrap_or(0)
    }

    pub fn view(&self, coordinator: &str) -> Value {
        json!({
            "swarm_id": self.swarm_id, "coordinator_session_id": coordinator,
            "title": self.title, "state": self.state, "plan": self.plan,
            "next_message_seq": self.next_seq, "prompts": self.prompts,
            "created_at_ms": self.created_at_ms, "updated_at_ms": self.updated_at_ms,
            "closed_at_ms": self.closed_at_ms,
        })
    }
}

#[derive(Debug, Serialize)]
pub struct StatusView {
    pub swarm: Option<Value>,
    pub members: Vec<Value>,
    pub tasks: Vec<Value>,
    pub cursors: Vec<Value>,
    pub role: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_member_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub self_member_name: Option<String>,
    pub visible_channels: Vec<String>,
}

impl StatusView {
    pub(super) fn new(
        swarm: Option<SwarmState>,
        caller: &Caller,
        workers: &Workers,
    ) -> Result<Self> {
        let Some(swarm) = swarm else {
            return Ok(Self {
                swarm: None,
                members: Vec::new(),
                tasks: Vec::new(),
                cursors: Vec::new(),
                role: COORDINATOR,
                self_member_id: None,
                self_member_name: None,
                visible_channels: vec![super::MAIN_CHANNEL.to_owned()],
            });
        };
        let id = &swarm.swarm_id;
        let me = caller.member(&swarm)?;
        let sees = |channel: &str| me.is_none_or(|me| me.channel == channel);
        let mut channels: Vec<_> = std::iter::once(super::MAIN_CHANNEL)
            .chain(swarm.members.iter().map(|m| m.channel.as_str()))
            .chain(swarm.tasks.iter().map(|t| t.channel.as_str()))
            .chain(swarm.messages.iter().map(|m| m.channel.as_str()))
            .filter(|channel| sees(channel))
            .map(str::to_owned)
            .collect();
        channels.sort_unstable();
        channels.dedup();
        let mut view = swarm.view(&caller.coordinator);
        if me.is_some() {
            // The plan can cover channels this member does not see.
            view["plan"] = Value::Null;
            view["coordinator_session_id"] = Value::Null;
        }
        Ok(Self {
            swarm: Some(view),
            members: swarm
                .members
                .iter()
                .map(|member| match me {
                    Some(me) if me.member_id != member.member_id => member.peer_view(id, workers),
                    _ => member.view(id, workers),
                })
                .collect(),
            tasks: swarm
                .tasks
                .iter()
                .filter(|task| sees(&task.channel))
                .map(|task| task.view(id))
                .collect(),
            cursors: swarm
                .cursors
                .iter()
                .filter(|(participant, _)| me.is_none_or(|me| me.member_id == **participant))
                .flat_map(|(participant, read)| {
                    read.iter().map(move |(channel, seq)| {
                        json!({
                            "swarm_id": id, "participant_id": participant,
                            "channel": channel, "last_read_seq": seq,
                        })
                    })
                })
                .collect(),
            role: if me.is_some() { "worker" } else { COORDINATOR },
            self_member_id: me.map(|me| me.member_id.clone()),
            self_member_name: me.map(|me| me.name.clone()),
            visible_channels: channels,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_worker_sees_no_private_fields_of_its_peers() {
        let member = |id: &str, channel: &str| {
            json!({
                "member_id": id, "name": id, "channel": channel, "workspace": "branch",
                "agent": {"provider": "any", "preset": null, "model": null},
                "write": false, "mcp": false, "status": "running", "held": false,
                "worker_id": format!("sub-{id}"), "session_id": format!("sess-{id}"),
                "error": "secret stderr", "created_at_ms": 1, "updated_at_ms": 1,
            })
        };
        let task = |channel: &str| {
            json!({
                "task_id": format!("task-{channel}"), "channel": channel, "title": "t",
                "body": "b", "status": "pending", "claimed_by_id": null,
                "claimed_by_name": null, "result_summary": null,
                "created_at_ms": 1, "updated_at_ms": 1,
            })
        };
        let swarm = json!({
            "swarm_id": "sw", "title": "Swarm", "state": "active",
            "plan": {"note": "secret plan"}, "next_seq": 1, "prompts": 4,
            "members": [member("alpha", "main"), member("beta", "hidden")],
            "tasks": [task("main"), task("hidden")], "messages": [],
            "cursors": {"beta": {"hidden": 3}}, "results": [],
            "created_at_ms": 1, "updated_at_ms": 1, "closed_at_ms": null,
        });
        let view = |member_id: Option<&str>| {
            let caller = Caller {
                coordinator: "lead".into(),
                member_id: member_id.map(str::to_owned),
            };
            let swarm = serde_json::from_value(swarm.clone()).unwrap();
            let view = StatusView::new(Some(swarm), &caller, &Workers::new());
            serde_json::to_value(view.unwrap()).unwrap()
        };
        let text = view(Some("alpha")).to_string();
        for private in [
            "secret plan",
            "sess-beta",
            "sub-beta",
            "task-hidden",
            "lead",
        ] {
            assert!(!text.contains(private), "{private}");
        }
        assert_eq!(text.matches("secret stderr").count(), 1, "only its own");
        assert!(text.contains("sess-alpha"));
        assert_eq!(view(Some("alpha"))["visible_channels"], json!(["main"]));
        assert!(view(None).to_string().contains("sess-beta"));
    }
}
