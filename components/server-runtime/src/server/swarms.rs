//! Swarm: sessions that work for one coordinator and talk on a shared board.
//!
//! The `swarm` Pack's actor holds the members, tasks, board and read
//! positions of a session's current swarm. This module turns API calls into
//! that actor's inputs. A member's worker is a durable subagent of the
//! coordinator, so it passes every check that a subagent does; `effects`
//! starts, wakes and stops it on the actor's request.
//!
//! Without a Home that runs the Pack, Swarm is unavailable and nothing else
//! changes.
pub mod effects;
mod hold;
pub mod http;
mod state;

use std::collections::BTreeMap;
use std::sync::{Arc, OnceLock, Weak};

use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use super::AppState;
use super::capability_exposure::{self, Capability};
use super::home_admission_http::HomeAdmissionHttpService;
use super::subagents;
use crate::acp::AgentCommand;
use crate::core::SessionMeta;
use crate::digest::hex_sha256;
use crate::machine_protocol::SWARM_LAUNCH_POLICY_PROTOCOL_VERSION;
use crate::runtime_wire::is_valid_swarm_member_name;
use cowboy::model::short_id::{TIER_M, TIER_S, mint_deterministic};
pub use state::StatusView;
use state::{Member, OpResult, SwarmState};

/// The Home Pack component that runs the swarm Pack.
pub const COMPONENT: &str = "swarm";
const COORDINATOR: &str = "coordinator";
const MAIN_CHANNEL: &str = "main";
const MAX_BODY_BYTES: usize = 8 * 1024;
const MAX_BRIEF_BYTES: usize = 32 * 1024;
const MAX_PLAN_BYTES: usize = 32 * 1024;
const MAX_SHARDS: usize = 6;

/// Set once at startup if the Home is configured to run the Pack. The Home's
/// owner decides when its writer closes.
#[derive(Default)]
pub struct Swarms(OnceLock<Weak<HomeAdmissionHttpService>>);

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SwarmError {
    pub code: &'static str,
    pub message: String,
}

impl SwarmError {
    pub fn new(code: &'static str, message: impl Into<String>) -> Self {
        Self {
            code,
            message: message.into(),
        }
    }

    fn unavailable() -> Self {
        Self::new("swarm_unavailable", "Swarm is not available on this host")
    }
}

impl From<subagents::SubagentError> for SwarmError {
    fn from(error: subagents::SubagentError) -> Self {
        Self::new(error.code, error.message)
    }
}

/// Offer Swarm from a Home that runs no Pack, to test what sessions see.
#[cfg(any(test, feature = "test-support"))]
pub fn offer_for_test(state: &AppState, home: &Arc<HomeAdmissionHttpService>) {
    let _ = state.swarms.0.set(Arc::downgrade(home));
}

type Result<T> = std::result::Result<T, SwarmError>;

/// Offer Swarm if `home` runs the Pack. Returns the effects it may propose.
pub async fn install(
    state: &Arc<AppState>,
    home: &Arc<HomeAdmissionHttpService>,
) -> crate::actor_runtime::EffectHandlers {
    if !home.runs_component(COMPONENT).await {
        return Default::default();
    }
    if let Err(error) = hold::correct(state, home).await {
        let error = format!("{error:#}");
        tracing::error!(error, "the sessions of open swarms may not be held");
    }
    let _ = state.swarms.0.set(Arc::downgrade(home));
    effects::handlers(state)
}

fn home(state: &AppState) -> Result<Arc<HomeAdmissionHttpService>> {
    let home = state.swarms.0.get().and_then(Weak::upgrade);
    home.ok_or_else(SwarmError::unavailable)
}

/// Whether `session_id` can coordinate a swarm here.
#[must_use]
pub fn session_supports_swarm(state: &AppState, session_id: &str) -> bool {
    home(state).is_ok()
        && subagents::parent_supports_subagent_worktrees(state, session_id)
        && state.hub.session_info(session_id).is_some_and(|info| {
            state
                .machine_control
                .machine_supports(&info.meta.machine_id, SWARM_LAUNCH_POLICY_PROTOCOL_VERSION)
        })
}

fn actor(coordinator: &str) -> String {
    format!("swarm:{coordinator}")
}

/// The swarm a session takes part in, and as whom.
struct Caller {
    coordinator: String,
    /// None for the coordinator itself.
    member_id: Option<String>,
}

impl Caller {
    fn of(state: &AppState, session_id: &str) -> Result<(Self, SessionMeta)> {
        let meta = state
            .hub
            .session_info(session_id)
            .ok_or_else(|| SwarmError::new("session_not_found", "caller session not found"))?
            .meta;
        let caller = match (&meta.swarm_member_id, &meta.swarm_coordinator_id) {
            (Some(member), Some(coordinator)) => Self {
                coordinator: coordinator.clone(),
                member_id: Some(member.clone()),
            },
            _ if meta.system
                || meta.closing
                || meta.is_orchestrated_child()
                || state.hub.is_managed_child(session_id) =>
            {
                return Err(SwarmError::new(
                    "permission_denied",
                    "this session cannot coordinate a swarm",
                ));
            }
            _ => Self {
                coordinator: session_id.to_owned(),
                member_id: None,
            },
        };
        Ok((caller, meta))
    }

    fn coordinator_only(&self) -> Result<()> {
        if self.member_id.is_none() {
            return Ok(());
        }
        Err(SwarmError::new(
            "permission_denied",
            "only the swarm coordinator can do this",
        ))
    }

    /// The caller's own member record, checked against the current swarm.
    fn member<'s>(&self, swarm: &'s SwarmState) -> Result<Option<&'s Member>> {
        let Some(id) = &self.member_id else {
            return Ok(None);
        };
        let member = swarm.live(id);
        member
            .map(Some)
            .ok_or_else(|| SwarmError::new("member_not_found", "swarm member not found"))
    }
}

async fn load(state: &AppState, coordinator: &str) -> Result<Option<SwarmState>> {
    let value = home(state)?
        .local_state(&actor(coordinator))
        .await
        .map_err(|error| failed(&error))?;
    value
        .map(serde_json::from_value)
        .transpose()
        .map_err(|error| failed(&error.into()))
}

async fn require(state: &AppState, coordinator: &str) -> Result<SwarmState> {
    let swarm = load(state, coordinator).await?;
    swarm.ok_or_else(|| SwarmError::new("swarm_not_found", "no swarm for session"))
}

fn failed(error: &anyhow::Error) -> SwarmError {
    let text = error.to_string();
    if text == "operation conflict" {
        return SwarmError::new(
            "operation_conflict",
            "operation id used with different arguments",
        );
    }
    tracing::warn!(error = text, "Swarm actor unavailable");
    SwarmError::unavailable()
}

/// The actor's name for a caller's operation.
fn op_id(session_id: &str, operation: &str) -> String {
    let key = serde_json::to_vec(&(session_id, operation)).unwrap_or_default();
    format!("swarm-{}", hex_sha256(&key))
}

/// Derived from the operation, so that a retry sends the same input.
fn derived_id(op: &str, prefix: &str, i: usize, len: usize) -> String {
    let digest = Sha256::digest(format!("{op}:{prefix}:{i}"));
    mint_deterministic(prefix, &digest, len)
}

fn fresh_operation() -> String {
    cowboy::model::short_id::mint_m("op")
}

struct Committed {
    swarm: SwarmState,
    result: OpResult,
    replayed: bool,
}

/// Commit one input. The coordinator's session is held from before a swarm
/// opens until it has closed.
async fn commit(
    state: &AppState,
    coordinator: &str,
    session_id: &str,
    operation: &str,
    input: Value,
) -> Result<Committed> {
    let held = hold::before(state, coordinator, &input).await?;
    let done = commit_input(state, coordinator, session_id, operation, input).await;
    hold::after(state, coordinator, held).await;
    done
}

/// Commit one input and read back what it did. A refusal is part of the
/// actor's state too, so a retry of the operation is refused the same way.
async fn commit_input(
    state: &AppState,
    coordinator: &str,
    session_id: &str,
    operation: &str,
    input: Value,
) -> Result<Committed> {
    let op = op_id(session_id, operation);
    let home = home(state)?;
    let name = actor(coordinator);
    let mut attempts = 0;
    let receipt = loop {
        let turn = home.component_turn(COMPONENT, &name, &op, input.clone());
        match turn.await {
            Ok(receipt) => break receipt,
            // Another turn of this actor committed first.
            Err(error) if error.to_string() == "stale revision" && attempts < 8 => {
                attempts += 1;
                tokio::time::sleep(std::time::Duration::from_millis(20 * attempts)).await;
            }
            Err(error) => return Err(failed(&error)),
        }
    };
    let swarm = require(state, coordinator).await?;
    let result = swarm.results.iter().find(|result| result.op == op).cloned();
    let result = result.unwrap_or_default();
    if let Some(error) = &result.error {
        return Err(state::refusal(error));
    }
    state
        .hub
        .broadcast_swarm_updated(coordinator, &swarm.swarm_id);
    Ok(Committed {
        swarm,
        result,
        replayed: receipt.replay,
    })
}

fn channel(raw: Option<&str>, default: &str) -> Result<String> {
    let channel = raw.map_or(default, str::trim);
    let named = |b: u8| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'-' | b'_');
    if (1..=32).contains(&channel.len()) && channel.bytes().all(named) {
        return Ok(channel.to_owned());
    }
    Err(SwarmError::new(
        "invalid_channel",
        "channel must be 1..32 lowercase ASCII chars [a-z0-9-_]",
    ))
}

fn bounded<'a>(text: &'a str, max: usize, what: &str) -> Result<&'a str> {
    let text = text.trim();
    if text.is_empty() || text.len() > max {
        return Err(SwarmError::new(
            "invalid_argument",
            format!("{what} must be 1..{max} bytes"),
        ));
    }
    Ok(text)
}

/// The channel a caller may use, and how the board names the caller.
fn speaker(
    caller: &Caller,
    swarm: &SwarmState,
    requested: Option<&str>,
) -> Result<(String, Value)> {
    let Some(member) = caller.member(swarm)? else {
        let by = json!({"id": COORDINATOR, "name": COORDINATOR, "kind": COORDINATOR});
        return Ok((channel(requested, MAIN_CHANNEL)?, by));
    };
    let channel = channel(requested, &member.channel)?;
    if channel != member.channel {
        return Err(SwarmError::new(
            "permission_denied",
            "worker is not subscribed to this channel",
        ));
    }
    let by = json!({"id": member.member_id, "name": member.name, "kind": "worker"});
    Ok((channel, by))
}

/// Read current Swarm overview. A worker sees its own channel only.
pub async fn swarm_status(state: &AppState, session_id: &str) -> Result<StatusView> {
    let (caller, _) = Caller::of(state, session_id)?;
    let swarm = load(state, &caller.coordinator).await?;
    let workers = workers(state, &caller.coordinator).await;
    StatusView::new(swarm, &caller, &workers)
}

type Workers = BTreeMap<String, crate::store::subagents::SubagentSessionRecord>;

/// What the host knows about the members' workers, by worker ID.
async fn workers(state: &AppState, coordinator: &str) -> Workers {
    let Some(store) = &state.store else {
        return Workers::new();
    };
    let rows = store.list_subagent_sessions(coordinator).await;
    rows.unwrap_or_default()
        .into_iter()
        .map(|row| (row.subagent_id.clone(), row))
        .collect()
}

async fn member_view(state: &AppState, coordinator: &str, swarm: &SwarmState, id: &str) -> Value {
    let workers = workers(state, coordinator).await;
    let member = swarm.members.iter().find(|m| m.member_id == id);
    member.map_or(Value::Null, |m| m.view(&swarm.swarm_id, &workers))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct AddWorkerRequest {
    name: String,
    brief: String,
    #[serde(default)]
    workspace: Option<String>,
    #[serde(default)]
    n: Option<usize>,
    #[serde(default)]
    tasks: Option<Vec<String>>,
    #[serde(default)]
    model: Option<String>,
    #[serde(default)]
    channel: Option<String>,
    #[serde(default)]
    read_only: Option<bool>,
    #[serde(default)]
    enable_write_tools: Option<bool>,
    #[serde(default)]
    enable_mcp_tools: Option<bool>,
    /// Tools still offer it, so say that it is gone instead of ignoring it.
    #[serde(default)]
    fork: Option<Value>,
}

struct Access {
    workspace: &'static str,
    write: bool,
    mcp: bool,
}

impl AddWorkerRequest {
    /// `inherit` is a read-only copy of the coordinator's working tree.
    fn access(&self) -> Result<Access> {
        let (workspace, inherit) = match self.workspace.as_deref().unwrap_or("inherit") {
            "inherit" => ("branch", true),
            "branch" => ("branch", false),
            "share" => ("share", false),
            _ => {
                return Err(SwarmError::new(
                    "invalid_workspace",
                    "workspace must be \"inherit\", \"share\", or \"branch\"",
                ));
            }
        };
        let read_only = inherit || self.read_only == Some(true);
        if read_only && (self.enable_write_tools == Some(true) || self.read_only == Some(false)) {
            return Err(SwarmError::new(
                "invalid_argument",
                "a read-only worker cannot have write tools; use \"share\" or \"branch\" without read_only",
            ));
        }
        Ok(Access {
            workspace,
            write: !read_only && self.enable_write_tools.unwrap_or(true),
            mcp: self.enable_mcp_tools.unwrap_or(false),
        })
    }

    /// One entry per worker, with the slice of work it was given.
    fn shards(&self) -> Result<Vec<Option<&str>>> {
        let shards = match (&self.tasks, self.n) {
            (Some(_), Some(_)) => Vec::new(),
            (Some(tasks), None) => tasks.iter().map(|task| Some(task.as_str())).collect(),
            (None, n) => vec![None; n.unwrap_or(1)],
        };
        if (1..=MAX_SHARDS).contains(&shards.len()) {
            return Ok(shards);
        }
        Err(SwarmError::new(
            "invalid_argument",
            "give either n or tasks, for 1..=6 workers",
        ))
    }
}

fn prompt(name: &str, channel: &str, access: &Access, brief: &str, shard: Option<&str>) -> String {
    let mut out = format!(
        "<matrix_swarm_member>\nMember name: {name}\nChannel: {channel}\n\
         Report progress, findings and blockers on the swarm board with swarm.post, and \
         @mention the member you address. Your final reply goes to the coordinator.\n"
    );
    if !access.write {
        out.push_str("Permissions: read-only. Do not write files or run mutating commands.\n");
    }
    out.push_str("</matrix_swarm_member>\n\nAssignment:\n");
    out.push_str(brief);
    if let Some(shard) = shard {
        out.push_str("\n\nYour slice:\n");
        out.push_str(shard);
    }
    out
}

/// Add members. Their workers start in the background; a worker that cannot
/// start leaves its member `failed` with the reason.
pub async fn swarm_add(
    state: &Arc<AppState>,
    session_id: &str,
    operation: &str,
    req: AddWorkerRequest,
) -> Result<Value> {
    let (caller, meta) = Caller::of(state, session_id)?;
    caller.coordinator_only()?;
    require_exposure(state, &meta)?;
    if !session_supports_swarm(state, session_id) {
        return Err(SwarmError::unavailable());
    }
    super::agents::initiated::child_of_allowed(state, session_id)
        .await
        .map_err(|refusal| SwarmError::new(refusal.code, refusal.message()))?;
    add_members(state, session_id, meta, operation, req).await
}

/// `swarm_add` once the caller is known to be allowed to.
pub(super) async fn add_members(
    state: &AppState,
    session_id: &str,
    meta: SessionMeta,
    operation: &str,
    req: AddWorkerRequest,
) -> Result<Value> {
    if !matches!(req.fork, None | Some(Value::Null | Value::Bool(false))) {
        return Err(SwarmError::new(
            "invalid_argument",
            "fork is not supported; put what the worker needs into its brief",
        ));
    }
    let access = req.access()?;
    let brief = bounded(&req.brief, MAX_BRIEF_BYTES, "brief")?;
    let model = subagents::validate_requested_model(&state.hub, session_id, req.model.as_deref())?;
    let channel = channel(req.channel.as_deref(), MAIN_CHANNEL)?;
    let shards = req.shards()?;
    let numbered = req.n.is_some() || req.tasks.is_some();
    let op = op_id(session_id, operation);
    let (mut members, mut tasks) = (Vec::new(), Vec::new());
    for (i, shard) in shards.into_iter().enumerate() {
        let name = match req.name.trim() {
            base if numbered => format!("{base}-{}", i + 1),
            name => name.to_owned(),
        };
        if !is_valid_swarm_member_name(&name) {
            return Err(SwarmError::new(
                "invalid_name",
                format!("invalid swarm worker name {name:?}"),
            ));
        }
        members.push(json!({
            "member_id": derived_id(&op, "smem", i, TIER_S), "name": name, "channel": channel,
            "agent": {"provider": meta.provider, "preset": null, "model": model},
            "workspace": access.workspace, "write": access.write, "mcp": access.mcp,
            "prompt": prompt(&name, &channel, &access, brief, shard),
        }));
        if let Some(shard) = shard {
            tasks.push(task(derived_id(&op, "task", i, TIER_M), &channel, shard)?);
        }
    }
    let input = json!({
        "type": "add", "swarm_id": derived_id(&op, "swm", 0, TIER_S), "title": "Swarm",
        "members": members, "tasks": tasks,
    });
    let done = commit(state, session_id, session_id, operation, input).await?;
    let workers = workers(state, session_id).await;
    let added = done.swarm.members.iter();
    let added: Vec<_> = added
        .filter(|member| done.result.members.contains(&member.member_id))
        .map(|member| member.view(&done.swarm.swarm_id, &workers))
        .collect();
    Ok(json!({"members": added, "replayed": done.replayed}))
}

fn task(task_id: String, channel: &str, body: &str) -> Result<Value> {
    let body = bounded(body, MAX_BODY_BYTES, "task")?;
    let title: String = body
        .lines()
        .next()
        .unwrap_or(body)
        .chars()
        .take(120)
        .collect();
    Ok(json!({"task_id": task_id, "channel": channel, "title": title, "body": body}))
}

fn require_exposure(state: &AppState, meta: &SessionMeta) -> Result<()> {
    if capability_exposure::policy(state, meta).swarm {
        return Ok(());
    }
    let (code, message) = capability_exposure::refusal(Capability::Swarm, meta);
    Err(SwarmError::new(code, message))
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PostMessageRequest {
    #[serde(default)]
    channel: Option<String>,
    body: String,
    #[serde(default)]
    mentions: Vec<String>,
    #[serde(default)]
    operation_id: Option<String>,
}

/// Post to the board as the caller, or as the owner of the coordinator.
pub async fn swarm_post(
    state: &AppState,
    session_id: &str,
    operation: Option<&str>,
    as_owner: bool,
    req: PostMessageRequest,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    let swarm = require(state, &caller.coordinator).await?;
    let (channel, mut by) = speaker(&caller, &swarm, req.channel.as_deref())?;
    if as_owner {
        by = json!({"id": "owner", "name": "owner", "kind": "owner"});
    }
    let body = bounded(&req.body, MAX_BODY_BYTES, "body")?;
    let operation = operation.map(str::to_owned).or(req.operation_id);
    let operation = operation.unwrap_or_else(fresh_operation);
    let input = json!({
        "type": "post", "by": by, "channel": channel, "body": body, "mentions": req.mentions,
    });
    let done = commit(state, &caller.coordinator, session_id, &operation, input).await?;
    let message = done.swarm.messages.iter();
    let message = message.clone().find(|m| Some(m.seq) == done.result.seq);
    let message = message.map(|m| m.view(&done.swarm.swarm_id));
    Ok(json!({"message": message, "replayed": done.replayed}))
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReadBoardRequest {
    #[serde(default)]
    pub channel: Option<String>,
    /// Return messages after this one. Defaults to the caller's position.
    #[serde(default)]
    pub since: Option<i64>,
    #[serde(default)]
    pub limit: Option<usize>,
    /// Leave the caller's position where it is.
    #[serde(default)]
    pub peek: bool,
    /// The newest messages instead of the unread ones.
    #[serde(default)]
    pub tail: bool,
}

pub async fn swarm_read(
    state: &AppState,
    session_id: &str,
    operation: Option<&str>,
    req: ReadBoardRequest,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    let swarm = require(state, &caller.coordinator).await?;
    let (channel, by) = speaker(&caller, &swarm, req.channel.as_deref())?;
    let me = caller.member_id.as_deref().unwrap_or(COORDINATOR);
    let limit = req.limit.unwrap_or(50).clamp(1, 100);
    let since = match req.since {
        Some(since) => since,
        None if req.tail => 0,
        None => swarm.position(me, &channel),
    };
    let unread: Vec<_> = swarm
        .messages
        .iter()
        .filter(|message| message.channel == channel && message.seq > since)
        .collect();
    let skip = if req.tail {
        unread.len().saturating_sub(limit)
    } else {
        0
    };
    let page: Vec<_> = unread.into_iter().skip(skip).take(limit).collect();
    let through = page.last().map_or(since, |message| message.seq);
    // Reading from past the caller's position would skip what is between.
    let advance =
        !req.peek && !req.tail && !page.is_empty() && since <= swarm.position(me, &channel);
    if advance {
        let input = json!({"type": "read", "by": by, "channel": channel, "through": through});
        let operation = operation.map_or_else(fresh_operation, str::to_owned);
        // A retry of a read is a new read from wherever the caller now is.
        let operation = format!("{operation}:{through}");
        commit(state, &caller.coordinator, session_id, &operation, input).await?;
    }
    let messages: Vec<_> = page.iter().map(|m| m.view(&swarm.swarm_id)).collect();
    Ok(json!({
        "messages": messages, "effective_since": since,
        "highest_returned_seq": through, "cursors_advanced": advance,
    }))
}

pub async fn swarm_claim(
    state: &AppState,
    session_id: &str,
    operation: &str,
    requested: Option<&str>,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    let swarm = require(state, &caller.coordinator).await?;
    let (own, by) = speaker(&caller, &swarm, requested)?;
    // A coordinator that names no channel takes from any.
    let channel = (caller.member_id.is_some() || requested.is_some()).then_some(own);
    let input = json!({"type": "claim", "by": by, "channel": channel});
    let done = commit(state, &caller.coordinator, session_id, operation, input).await?;
    Ok(json!({"task": done.task(), "replayed": done.replayed}))
}

impl Committed {
    fn task(&self) -> Option<Value> {
        let id = self.result.task_id.as_ref()?;
        let task = self.swarm.tasks.iter().find(|t| t.task_id == *id)?;
        Some(task.view(&self.swarm.swarm_id))
    }
}

pub async fn swarm_complete_task(
    state: &AppState,
    session_id: &str,
    operation: &str,
    task_id: &str,
    summary: &str,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    let swarm = require(state, &caller.coordinator).await?;
    let (_, by) = speaker(&caller, &swarm, None)?;
    if summary.len() > MAX_BODY_BYTES {
        return Err(SwarmError::new("invalid_argument", "summary is too long"));
    }
    let input =
        json!({"type": "complete", "by": by, "task_id": task_id, "summary": summary.trim()});
    let done = commit(state, &caller.coordinator, session_id, operation, input).await?;
    let message = done.swarm.messages.iter();
    let message = message.clone().find(|m| Some(m.seq) == done.result.seq);
    Ok(json!({
        "task": done.task(), "message": message.map(|m| m.view(&done.swarm.swarm_id)),
        "replayed": done.replayed,
    }))
}

#[derive(Clone, Copy, Debug)]
pub enum MemberAction {
    /// Cancel the member's turn and stop waking it.
    Hold,
    Resume,
    Kill,
}

pub async fn change_member(
    state: &AppState,
    session_id: &str,
    operation: Option<&str>,
    name_or_id: &str,
    action: MemberAction,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    caller.coordinator_only()?;
    let id = find_member(state, session_id, name_or_id).await?;
    let action = match action {
        MemberAction::Hold => "hold",
        MemberAction::Resume => "resume",
        MemberAction::Kill => "kill",
    };
    let operation = operation.map_or_else(fresh_operation, str::to_owned);
    let input = json!({"type": action, "member_id": id});
    let done = commit(state, session_id, session_id, &operation, input).await?;
    let member = member_view(state, session_id, &done.swarm, &id).await;
    Ok(json!({"member": member}))
}

/// Names can be reused once a member has ended; IDs cannot.
async fn find_member(state: &AppState, coordinator: &str, name_or_id: &str) -> Result<String> {
    let swarm = require(state, coordinator).await?;
    let member = swarm
        .members
        .iter()
        .find(|m| m.member_id == name_or_id || (m.live() && m.name == name_or_id));
    member
        .map(|m| m.member_id.clone())
        .ok_or_else(|| SwarmError::new("member_not_found", "swarm member not found"))
}

/// Change the model of a member's worker from its next turn on.
pub async fn swarm_model(
    state: &AppState,
    session_id: &str,
    operation: &str,
    name_or_id: &str,
    model: &str,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    caller.coordinator_only()?;
    let model = subagents::validate_requested_model(&state.hub, session_id, Some(model))?;
    let id = find_member(state, session_id, name_or_id).await?;
    let input = json!({"type": "model", "member_id": id, "model": model});
    let done = commit(state, session_id, session_id, operation, input).await?;
    let worker = done.swarm.members.iter().find(|m| m.member_id == id);
    if let Some(worker) = worker.and_then(|m| m.session_id.as_deref()) {
        let (option, value) = ("model".to_owned(), json!(model));
        state
            .hub
            .set_config_preference(worker, option.clone(), value.clone())
            .map_err(|error| SwarmError::new("invalid_model", error))?;
        let set = AgentCommand::SetConfigOption {
            config_id: option,
            value,
        };
        let _ = state.supervisor.send(worker, set);
    }
    let member = member_view(state, session_id, &done.swarm, &id).await;
    Ok(json!({"member": member}))
}

/// The coordinator's models, which its workers can use.
pub fn swarm_models(state: &AppState, session_id: &str) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    home(state)?;
    let options = state.hub.persisted_config_options(&caller.coordinator);
    let option = options.as_ref().and_then(Value::as_array).and_then(|all| {
        all.iter()
            .find(|option| option["id"].as_str() == Some("model"))
    });
    let mut models = Vec::new();
    collect_models(
        option.map_or(&Value::Null, |option| &option["options"]),
        &mut models,
    );
    Ok(json!({
        "current_model": option.map(|option| &option["currentValue"]),
        "models": models,
    }))
}

fn collect_models(options: &Value, out: &mut Vec<Value>) {
    for item in options.as_array().into_iter().flatten() {
        if let Some(id) = item["value"].as_str() {
            out.push(json!({"id": id, "name": item["name"].as_str().unwrap_or(id)}));
        }
        collect_models(&item["options"], out);
    }
}

#[derive(Debug, Deserialize)]
pub struct PlanTaskInput {
    #[serde(default)]
    pub title: Option<String>,
    #[serde(default)]
    pub body: Option<String>,
    #[serde(default)]
    pub channel: Option<String>,
}

/// Set the title, or the plan and its new tasks. Either can start a swarm.
pub async fn swarm_describe(
    state: &AppState,
    session_id: &str,
    operation: &str,
    change: Describe,
) -> Result<Value> {
    let (caller, meta) = Caller::of(state, session_id)?;
    caller.coordinator_only()?;
    let current = load(state, session_id).await?;
    if current.is_none_or(|swarm| !swarm.active()) {
        require_exposure(state, &meta)?;
        if !session_supports_swarm(state, session_id) {
            return Err(SwarmError::unavailable());
        }
    }
    let op = op_id(session_id, operation);
    let swarm_id = derived_id(&op, "swm", 0, TIER_S);
    let input = match change {
        Describe::Title(title) => {
            json!({"type": "title", "swarm_id": swarm_id, "title": bounded(&title, 200, "title")?})
        }
        Describe::Plan(plan, tasks) => {
            if plan.to_string().len() > MAX_PLAN_BYTES {
                return Err(SwarmError::new("invalid_argument", "plan is too long"));
            }
            let tasks = tasks
                .iter()
                .enumerate()
                .map(|(i, new)| {
                    let channel = channel(new.channel.as_deref(), MAIN_CHANNEL)?;
                    let title = new.title.as_deref().unwrap_or_default();
                    let body = new.body.as_deref().filter(|body| !body.trim().is_empty());
                    let mut task = task(
                        derived_id(&op, "task", i, TIER_M),
                        &channel,
                        body.unwrap_or(title),
                    )?;
                    if !title.trim().is_empty() {
                        task["title"] = json!(bounded(title, 200, "task title")?);
                    }
                    Ok(task)
                })
                .collect::<Result<Vec<_>>>()?;
            json!({
                "type": "plan", "swarm_id": swarm_id, "title": "Swarm",
                "plan": plan, "tasks": tasks,
            })
        }
    };
    let done = commit(state, session_id, session_id, operation, input).await?;
    Ok(json!({"swarm": done.swarm.view(session_id)}))
}

pub enum Describe {
    Title(String),
    Plan(Value, Vec<PlanTaskInput>),
}

/// Stop every worker and end the swarm. Adding a member starts a new one.
pub async fn close_swarm(
    state: &AppState,
    session_id: &str,
    operation: Option<&str>,
) -> Result<Value> {
    let (caller, _) = Caller::of(state, session_id)?;
    caller.coordinator_only()?;
    require(state, session_id).await?;
    let operation = operation.map_or_else(fresh_operation, str::to_owned);
    let input = json!({"type": "close"});
    let done = commit(state, session_id, session_id, &operation, input).await?;
    Ok(json!({"swarm": done.swarm.view(session_id)}))
}

/// What became of `operation`, if the swarm still remembers it.
pub async fn receipt(state: &AppState, session_id: &str, operation: &str) -> Result<Option<Value>> {
    let (caller, _) = Caller::of(state, session_id)?;
    let op = op_id(session_id, operation);
    let swarm = load(state, &caller.coordinator).await?;
    let result = swarm.and_then(|swarm| swarm.results.into_iter().find(|r| r.op == op));
    Ok(result.map(|result| {
        let status = if result.error.is_some() {
            "refused"
        } else {
            "completed"
        };
        json!({
            "status": status, "action": format!("swarm.{}", result.action),
            "error": result.error, "members": result.members,
            "task_id": result.task_id, "seq": result.seq,
        })
    }))
}
