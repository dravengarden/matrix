//! The effects a swarm's actor may ask for. Each acts as the coordinator
//! session and goes through the durable subagent path, which checks the
//! account, capacity, worktree and mode. A start or wake sends a prompt, so it
//! waits here until the worker can take it and is then tried once.
use std::sync::Arc;

use anyhow::{Context, Result, anyhow};
use futures::future::BoxFuture;
use serde::Deserialize;
use serde_json::{Value, json};

use super::state::SwarmState;
use super::{COMPONENT, load};
use crate::actor_ledger::EffectOutcome;
use crate::actor_runtime::{EffectHandler, EffectHandlers, EffectReply, EffectRequest};
use crate::digest::hex_sha256;
use crate::runtime_wire::SwarmLaunchPolicy;
use crate::server::AppState;
use crate::server::subagents::{
    self, SendSubagentRequest, StartSubagentRequest, SubagentError, stop_subagent_turn,
};
use crate::store::subagents::{MAX_ACTIVE_TIER_B_PER_PARENT, SubagentState};

#[derive(Clone, Copy)]
enum Kind {
    Start,
    Wake,
    Stop,
}

/// Turns one worker may take, its first included.
const MAX_MEMBER_TURNS: i64 = 30;

struct Handler(Arc<AppState>, Kind);

pub(super) fn handlers(state: &Arc<AppState>) -> EffectHandlers {
    let handler = |kind| Handler(state.clone(), kind);
    EffectHandlers::default()
        .with(COMPONENT, "swarm.start_worker", handler(Kind::Start))
        .with(COMPONENT, "swarm.wake_member", handler(Kind::Wake))
        .with(COMPONENT, "swarm.stop_worker", handler(Kind::Stop))
}

#[derive(Deserialize)]
struct Agent {
    provider: String,
    model: Option<String>,
}

#[derive(Deserialize)]
struct Start {
    member_id: String,
    name: String,
    agent: Agent,
    workspace: String,
    write: bool,
    mcp: bool,
    prompt: String,
}

#[derive(Deserialize)]
struct Wake {
    member_id: String,
    worker_id: String,
    text: String,
}

#[derive(Deserialize)]
struct Stop {
    member_id: String,
    worker_id: String,
    kill: bool,
}

fn applied(result: Value) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::Applied,
        actual_minor: 0,
        result,
    }
}

fn refused(member_id: &str, error: impl Into<String>) -> EffectReply {
    EffectReply {
        outcome: EffectOutcome::NotApplied,
        actual_minor: 0,
        result: json!({"member_id": member_id, "error": error.into()}),
    }
}

fn settle(member_id: &str, error: SubagentError) -> Result<EffectReply> {
    // Storage can fail after it admitted the turn. Every other error is
    // returned before a prompt goes out.
    if error.code == "storage_error" {
        return Err(anyhow!("{}: {}", error.code, error.message));
    }
    Ok(refused(member_id, error.message))
}

/// Subagent operations accept a bounded ID, which an effect ID may not be.
fn operation(request: &EffectRequest) -> String {
    format!("swarm-{}", &hex_sha256(request.effect_id.as_bytes())[..32])
}

impl Handler {
    /// The coordinator, unless it is gone or on its way out.
    fn coordinator<'r>(&self, request: &'r EffectRequest) -> Result<Option<&'r str>> {
        let session = request.actor.strip_prefix("swarm:");
        let session = session.context("not a swarm actor")?;
        let info = self.0.hub.session_info(session);
        let usable = info.is_some_and(|i| !i.meta.closing && i.meta.trashed_at_ms.is_none());
        Ok(usable.then_some(session))
    }

    async fn swarm(&self, coordinator: &str) -> Result<Option<SwarmState>> {
        let swarm = load(&self.0, coordinator).await;
        Ok(swarm
            .map_err(|error| anyhow!(error.message))?
            .filter(SwarmState::active))
    }

    /// Whether the actor still wants this member's worker.
    async fn wanted(&self, coordinator: &str, member_id: &str) -> Result<bool> {
        let swarm = self.swarm(coordinator).await?;
        Ok(swarm.is_some_and(|swarm| swarm.live(member_id).is_some()))
    }

    /// Whether the worker is idle, if there is one, and has a free slot. A
    /// request that would be refused anyway need not wait.
    async fn can_prompt(&self, request: &EffectRequest) -> Result<bool> {
        let payload = &request.payload;
        let Some(coordinator) = self.coordinator(request)? else {
            return Ok(true);
        };
        let swarm = self.swarm(coordinator).await?;
        let member = payload["member_id"].as_str().unwrap_or_default();
        let Some(held) = swarm.and_then(|swarm| swarm.live(member).map(|m| m.held)) else {
            return Ok(true);
        };
        let store = self.0.store.as_ref().context("no durable storage")?;
        let rows = store.list_subagent_sessions(coordinator).await?;
        let active = rows.iter().filter(|row| row.state.is_active()).count();
        let worker = payload["worker_id"].as_str();
        let idle = rows
            .iter()
            .filter(|row| Some(row.subagent_id.as_str()) == worker)
            .all(|row| !row.state.is_active());
        Ok(!held && idle && (active as i64) < MAX_ACTIVE_TIER_B_PER_PARENT)
    }

    async fn start(&self, request: &EffectRequest) -> Result<EffectReply> {
        let input: Start = serde_json::from_value(request.payload.clone())?;
        let member_id = input.member_id.as_str();
        let Some(coordinator) = self.coordinator(request)? else {
            return Ok(refused(member_id, "the coordinator session is gone"));
        };
        let swarm = self.swarm(coordinator).await?;
        let Some(swarm) = swarm.filter(|swarm| swarm.live(member_id).is_some()) else {
            return Ok(refused(member_id, "the member was removed"));
        };
        let meta = self.0.hub.session_info(coordinator).map(|info| info.meta);
        if meta.is_some_and(|meta| meta.provider != input.agent.provider) {
            return Ok(refused(
                member_id,
                "workers run on the coordinator's Provider",
            ));
        }
        let start = StartSubagentRequest {
            prompt: input.prompt,
            role: Some(input.name.clone()),
            workspace: input.workspace,
            model: input.agent.model,
            swarm: SwarmLaunchPolicy {
                swarm_id: swarm.swarm_id,
                coordinator_session_id: coordinator.to_owned(),
                member_id: member_id.to_owned(),
                member_name: input.name,
                depth: 1,
                enable_write_tools: input.write,
                enable_mcp_tools: input.mcp,
            },
        };
        let operation = operation(request);
        let started = subagents::start_subagent(&self.0, coordinator, &operation, start).await;
        let worker = match started {
            Ok((worker, _)) => worker,
            Err(error) => return settle(member_id, error),
        };
        if matches!(worker.state, SubagentState::Failed | SubagentState::Killed) {
            let error = worker.error.unwrap_or_else(|| "the worker ended".into());
            return Ok(refused(member_id, error));
        }
        // It can have been removed, with nothing to stop yet, meanwhile.
        if !self.wanted(coordinator, member_id).await? {
            let store = self
                .0
                .store
                .as_ref()
                .context("durable storage unavailable")?;
            if let Some(row) = store
                .mark_subagent_stopping(coordinator, &worker.subagent_id, subagents::now_ms())
                .await?
            {
                subagents::stop_marked_child(&self.0, row).await;
            }
            return Ok(refused(member_id, "the member was removed"));
        }
        Ok(applied(json!({
            "member_id": member_id, "worker_id": worker.subagent_id,
            "session_id": worker.child_session_id,
        })))
    }

    async fn wake(&self, request: &EffectRequest) -> Result<EffectReply> {
        let input: Wake = serde_json::from_value(request.payload.clone())?;
        let member_id = input.member_id.as_str();
        let Some(coordinator) = self.coordinator(request)? else {
            return Ok(refused(member_id, "the coordinator session is gone"));
        };
        if !self.wanted(coordinator, member_id).await? {
            return Ok(refused(member_id, "the member was removed"));
        }
        let store = self.0.store.as_ref().context("no durable storage")?;
        let row = store
            .subagent_session(coordinator, &input.worker_id)
            .await?;
        if row.is_some_and(|row| row.turn_count >= MAX_MEMBER_TURNS) {
            return Ok(refused(member_id, "the member used up its turns"));
        }
        let send = SendSubagentRequest {
            subagent_id: input.worker_id,
            message: input.text,
        };
        let operation = operation(request);
        match subagents::send_subagent_message(&self.0, coordinator, &operation, send).await {
            Ok(_) => Ok(applied(json!({"member_id": member_id}))),
            Err(error) => settle(member_id, error),
        }
    }

    async fn stop(&self, request: &EffectRequest) -> Result<EffectReply> {
        let input: Stop = serde_json::from_value(request.payload.clone())?;
        let session = request.actor.strip_prefix("swarm:");
        let coordinator = session.context("not a swarm actor")?;
        if input.kill {
            self.kill(coordinator, &input.worker_id).await?;
        } else if let Some(store) = &self.0.store
            && let Some(row) = store
                .subagent_session(coordinator, &input.worker_id)
                .await?
            && let Some(turn) = store
                .subagent_turn(&row.subagent_id, row.active_turn_seq)
                .await?
            && row.state == SubagentState::Running
            && let Some(target) = turn.stop_target()
        {
            // A turn that ends first needs no stop.
            let _ = stop_subagent_turn(
                &self.0,
                coordinator,
                &row.subagent_id,
                &target,
                &operation(request),
            )
            .await;
        }
        Ok(applied(json!({"member_id": input.member_id})))
    }

    async fn kill(&self, coordinator: &str, worker_id: &str) -> Result<()> {
        subagents::kill_subagents(&self.0, coordinator, Some(vec![worker_id.into()]), false)
            .await
            .map(|_| ())
            .map_err(|error| anyhow!("{}: {}", error.code, error.message))
    }
}

impl EffectHandler for Handler {
    fn sends_prompt(&self) -> bool {
        !matches!(self.1, Kind::Stop)
    }

    fn ready(&self, request: EffectRequest) -> BoxFuture<'_, Result<bool>> {
        Box::pin(async move { self.can_prompt(&request).await })
    }

    fn dispatch(&self, request: EffectRequest) -> BoxFuture<'_, Result<EffectReply>> {
        Box::pin(async move {
            let reply = match self.1 {
                Kind::Start => self.start(&request).await,
                Kind::Wake => self.wake(&request).await,
                Kind::Stop => self.stop(&request).await,
            }?;
            if let Some(coordinator) = request.actor.strip_prefix("swarm:")
                && let Ok(Some(swarm)) = load(&self.0, coordinator).await
            {
                self.0
                    .hub
                    .broadcast_swarm_updated(coordinator, &swarm.swarm_id);
            }
            Ok(reply)
        })
    }
}
