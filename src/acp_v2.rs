//! ACP v2 negotiation and foreground accounting. A prompt acknowledgment is
//! evidence of insertion. The session's foreground state settles the run.

use std::future::Future;
use std::path::PathBuf;
use std::pin::Pin;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use agent_client_protocol::RequestCancellationHandle;
use agent_client_protocol::schema::ProtocolVersion;
use agent_client_protocol::v1::schema as v1;
use agent_client_protocol::v2::{self, InitializeOutcome, schema};
use agent_client_protocol::{
    Agent, Client, ConnectTo, ConnectionTo, Error, SelectedInitializeResponse,
};
use parking_lot::Mutex;
use serde::{Serialize, de::DeserializeOwned};
use serde_json::{Value, json};
use sha2::{Digest as _, Sha256};
use tokio::sync::{mpsc, oneshot, watch};

use super::{
    ActivePrompt, AgentCommand, ClientState, Event, NativeStart, SessionProtocol, StartupPhase,
    background_tasks, prompt_finish, requests,
};

#[path = "acp_v2/keeper_tasks.rs"]
mod keeper_tasks;
#[path = "acp_v2/oneshot.rs"]
pub(super) mod oneshot_cli;
#[path = "acp_v2/terminals.rs"]
mod terminals;
#[path = "acp_v2/updates.rs"]
mod updates;
pub(super) use updates::{config_options, report_commands};

#[derive(Debug)]
pub(super) struct UseFreshV1;

impl std::fmt::Display for UseFreshV1 {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("agent selected ACP v1")
    }
}

impl std::error::Error for UseFreshV1 {}

#[derive(Debug)]
pub(super) struct ResumeOpenRun;

impl std::fmt::Display for ResumeOpenRun {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ACP v2 transport closed during foreground work")
    }
}

impl std::error::Error for ResumeOpenRun {}

pub(super) fn offer_for(
    spec: &crate::provider::LaunchSpec,
    sink: &Arc<dyn crate::agent_sink::AgentSink>,
    session_id: &str,
) -> bool {
    match spec.id.as_str() {
        "codex" => {
            !sink.session_is_managed_read_only(session_id)
                || spec.args.iter().any(|arg| {
                    matches!(
                        arg.as_str(),
                        "--cowboy-managed-profile=read-only-v1"
                            | "--cowboy-managed-profile=image-v1"
                    )
                })
        }
        "claude-code" => spec
            .env
            .get("COWBOY_CLAUDE_ACP_V2")
            .is_some_and(|flag| flag == "1"),
        _ => spec.acp_v2_required,
    }
}

#[allow(clippy::too_many_arguments)] // A complete, protocol-specific connection attempt.
#[allow(clippy::too_many_lines)] // Keep the typed ACP notification and request registrations together.
pub(super) async fn connect(
    transport: impl ConnectTo<Client>,
    state: &Arc<ClientState>,
    start: NativeStart,
    cwd: PathBuf,
    commands: &mut mpsc::UnboundedReceiver<AgentCommand>,
    phase: &watch::Sender<StartupPhase>,
    runtime: Arc<Session>,
    downgrade: &AtomicBool,
) -> Result<(), Error> {
    let updates = Arc::clone(&runtime);
    let notification_state = Arc::clone(state);
    let permission_state = Arc::clone(state);
    let elicitation_state = Arc::clone(state);
    let completion_state = Arc::clone(state);
    let btw_state = Arc::clone(state);
    Client
        .v2()
        .name("cowboy")
        .on_receive_notification(
            async move |update: super::btw::Update, _: v2::ConnectionTo<Agent>| {
                super::btw::update(&btw_state, update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |update: schema::UpdateSessionNotification, _: v2::ConnectionTo<Agent>| {
                updates.notification(&notification_state, update);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_notification(
            async move |update: schema::CompleteElicitationNotification,
                        _: v2::ConnectionTo<Agent>| {
                super::complete_url_elicitation(
                    &completion_state,
                    update.elicitation_id.0.as_ref(),
                );
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .on_receive_request(
            async move |request: schema::RequestPermissionRequest,
                        responder,
                        cx: v2::ConnectionTo<Agent>| {
                let id = serde_json::to_string(responder.id())
                    .unwrap_or_else(|_| responder.id().to_string());
                let request = permission_request(request, &id)?;
                requests::permission(
                    &permission_state,
                    &request,
                    id,
                    responder.cancellation(),
                    &cx.into_raw(),
                    move |result| match result.and_then(cast) {
                        Ok(value) => responder.respond(value),
                        Err(error) => responder.respond_with_error(error),
                    },
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .on_receive_request(
            async move |request: schema::CreateElicitationRequest,
                        responder,
                        cx: v2::ConnectionTo<Agent>| {
                let id = serde_json::to_string(responder.id())
                    .unwrap_or_else(|_| responder.id().to_string());
                requests::elicitation(
                    &elicitation_state,
                    &cast(request)?,
                    id,
                    responder.cancellation(),
                    &cx.into_raw(),
                    move |result| match result.and_then(cast) {
                        Ok(value) => responder.respond(value),
                        Err(error) => responder.respond_with_error(error),
                    },
                )
            },
            agent_client_protocol::on_receive_request!(),
        )
        .connect_with(transport, async move |cx: v2::ConnectionTo<Agent>| {
            // Only the two original offer arms can enter this connection
            // without a signed requirement. Keep the v1 driver independent.
            let required = !matches!(state.provider_id.as_str(), "codex" | "claude-code");
            let initialize = initialize(&cx, required).await.map_err(|error| {
                super::projected_auth_error(
                    &state.provider_id,
                    state.service_auth_projected,
                    !start.has_history(),
                    error,
                )
            })?;
            let Some(init) = initialize else {
                downgrade.store(true, Ordering::Release);
                return Ok(());
            };
            runtime.keeper_tasks.negotiate(&state.provider_id, &init);
            runtime.restore_goal_activity(state);
            let eof = cx.clone();
            let transport = Arc::clone(&runtime);
            tokio::select! {
                biased;
                result = super::run_session(
                    state, cx.into_raw(), start, cwd, commands, &state.provider_id,
                    phase, SessionProtocol::V2(init, runtime),
                ) => result,
                () = eof.incoming_closed() => {
                    transport.transport_closed.store(true, Ordering::Release);
                    Err(Error::new(-32603, "ACP v2 transport closed"))
                }
            }
        })
        .await
}

fn permission_request(
    request: schema::RequestPermissionRequest,
    request_id: &str,
) -> Result<v1::RequestPermissionRequest, Error> {
    let subject: Value = cast(request.subject)?;
    let mut tool = subject.get("toolCall").cloned().unwrap_or_else(|| {
        json!({
            "toolCallId": subject.get("toolCallId").cloned().unwrap_or_else(|| json!(request_id)),
        })
    });
    tool["title"] = json!(request.title);
    if let Some(description) = request.description {
        tool["description"] = json!(description);
    }
    cast(json!({ "sessionId": request.session_id, "toolCall": tool, "options": request.options }))
}

// A v1 offer uses a new process and a v1 SDK connection. In particular the
// v2 connection stays uninitialized after LowerVersion.
pub(super) async fn initialize(
    connection: &v2::ConnectionTo<Agent>,
    required: bool,
) -> Result<Option<Box<schema::InitializeResponse>>, Error> {
    let downgrade = || {
        if required {
            Err(Error::new(-32022, "This agent must speak ACP v2"))
        } else {
            Ok(None)
        }
    };
    let request = schema::InitializeRequest::new(
        ProtocolVersion::V2,
        schema::Implementation::new("cowboy", env!("CARGO_PKG_VERSION")),
    )
    .capabilities(
        schema::ClientCapabilities::new().elicitation(
            schema::ElicitationCapabilities::new()
                .form(schema::ElicitationFormCapabilities::new())
                .url(schema::ElicitationUrlCapabilities::new()),
        ),
    )
    .meta(crate::acp_wrap_up::clean_recycle_initialize_meta());
    match connection.send_initialize(request).block_task().await {
        Ok(InitializeOutcome::Initialized(response)) => Ok(Some(response)),
        Ok(InitializeOutcome::LowerVersion(mismatch))
            if matches!(mismatch.response, SelectedInitializeResponse::V1(_)) =>
        {
            downgrade()
        }
        Ok(_) => Err(Error::invalid_request().data("Unsupported ACP initialization response")),
        Err(error) if permits_v1_retry(&error) => downgrade(),
        Err(error) => Err(error),
    }
}

fn permits_v1_retry(error: &Error) -> bool {
    error.code == schema::ErrorCode::UnsupportedProtocolVersion
        && error
            .data
            .as_ref()
            .and_then(|data| {
                serde_json::from_value::<schema::UnsupportedProtocolVersionErrorData>(data.clone())
                    .ok()
            })
            .is_some_and(|data| {
                data.requested == ProtocolVersion::V2
                    && data.supported.contains(&ProtocolVersion::V1)
            })
}

/// Use the Controller's durable prompt command identity. Resubmitting an
/// ambiguous protocol request uses the exact same key after process restart.
pub(super) fn prompt_key(command_id: &str) -> schema::IdempotencyKey {
    let digest = Sha256::digest(command_id.as_bytes());
    schema::IdempotencyKey::new(format!("cowboy:{digest:x}")).expect("fixed length ACP key")
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
enum Foreground {
    #[default]
    Unknown,
    Idle,
    Running,
    RequiresAction,
}

impl Foreground {
    fn is_active(self) -> bool {
        matches!(self, Self::Running | Self::RequiresAction)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) enum Delivery {
    Sending,
    Accepted(schema::MessageId),
    Ambiguous,
    Unconfirmed,
}

#[derive(Debug)]
pub(super) struct OpenRun {
    id: String,
    prompt_key: Option<schema::IdempotencyKey>,
    delivery: Option<Delivery>,
    settlement: Option<schema::IdleStateUpdate>,
    settled: bool,
    observed_active: bool,
    cancelled: bool,
}

impl OpenRun {
    pub(super) fn prompt(id: String, key: schema::IdempotencyKey) -> Self {
        Self {
            id,
            prompt_key: Some(key),
            delivery: Some(Delivery::Sending),
            settlement: None,
            settled: false,
            observed_active: false,
            cancelled: false,
        }
    }

    fn autonomous(id: String) -> Self {
        Self {
            id,
            prompt_key: None,
            delivery: None,
            settlement: None,
            settled: false,
            observed_active: true,
            cancelled: false,
        }
    }

    pub(super) fn take_settlement(&mut self) -> Option<schema::IdleStateUpdate> {
        // A very short turn can be idle before the insertion reply arrives.
        if !self.cancelled
            && self
                .delivery
                .as_ref()
                .is_some_and(|delivery| matches!(delivery, Delivery::Sending | Delivery::Ambiguous))
        {
            return None;
        }
        let mut settlement = self.settlement.take()?;
        if self.delivery == Some(Delivery::Unconfirmed) {
            // The session settled, but its outcome and usage cannot be attributed
            // to a particular message when the insertion could not be verified.
            settlement.stop_reason = None;
            settlement.usage = None;
        }
        self.settled = true;
        Some(settlement)
    }
}

#[derive(Default)]
pub(super) struct ForegroundRuns {
    foreground: Foreground,
    run: Option<OpenRun>,
    // Updates between the resume request and its response can carry a current
    // snapshot. The replay marker excludes foreground history from settlement.
    resuming: Option<Resume>,
    awaiting_current_snapshot: bool,
}

#[derive(Default)]
struct Resume {
    latest: Option<schema::StateUpdate>,
    replaying_history: bool,
    retained_prompt: Option<RetainedPrompt>,
}

struct RetainedPrompt {
    identity: RetainedMessage,
    found: Option<schema::MessageId>,
}

enum RetainedMessage {
    Exact(schema::MessageId),
    ClaudePrefix(String),
}

impl RetainedMessage {
    fn for_prompt(
        provider: &str,
        session: &schema::SessionId,
        key: &schema::IdempotencyKey,
    ) -> Option<Self> {
        match provider {
            "codex" => {
                // The pinned adapter stores the hash of this JSON pair.
                let digest = Sha256::digest(json!([session, key]).to_string().as_bytes());
                Some(Self::Exact(schema::MessageId::new(format!(
                    "acp-prompt-v1:{digest:x}"
                ))))
            }
            "claude-code" => {
                // Claude's prompt-keys.ts reserves the last four hex digits
                // for a native insertion attempt. Match the UUID prefix.
                let scope = format!("{}\n{}", session.0, key.as_str());
                let digest = Sha256::digest(scope.as_bytes());
                let mut uuid = [0_u8; 16];
                uuid.copy_from_slice(&digest[..16]);
                uuid[6] = (uuid[6] & 0x0f) | 0x80;
                uuid[8] = (uuid[8] & 0x3f) | 0x80;
                let uuid = uuid::Uuid::from_bytes(uuid).to_string();
                Some(Self::ClaudePrefix(uuid[..32].to_owned()))
            }
            _ => None,
        }
    }

    fn matches(&self, candidate: &schema::MessageId) -> bool {
        match self {
            Self::Exact(id) => id == candidate,
            Self::ClaudePrefix(prefix) => candidate.0.strip_prefix(prefix).is_some_and(|suffix| {
                suffix.len() == 4 && suffix.bytes().all(|byte| byte.is_ascii_hexdigit())
            }),
        }
    }
}

impl ForegroundRuns {
    pub(super) fn start_prompt(&mut self, run: OpenRun) -> Result<(), Error> {
        if self.run.as_ref().is_some_and(|run| !run.settled) {
            return Err(Error::invalid_request().data("ACP foreground run is already open"));
        }
        self.run = Some(run);
        Ok(())
    }

    pub(super) fn accepted(&mut self, run_id: &str, message_id: schema::MessageId) {
        if let Some(run) = &mut self.run
            && run.id == run_id
            && !run.settled
        {
            run.delivery = Some(Delivery::Accepted(message_id));
        }
    }

    pub(super) fn disconnected(&mut self) {
        self.foreground = Foreground::Unknown;
        self.resuming = None;
        self.awaiting_current_snapshot = true;
        if let Some(run) = &mut self.run
            && run.delivery == Some(Delivery::Sending)
        {
            run.delivery = Some(Delivery::Ambiguous);
        }
    }

    fn begin_resume(&mut self, retained_id: Option<RetainedMessage>) {
        self.awaiting_current_snapshot = true;
        self.resuming = Some(Resume {
            replaying_history: retained_id.is_some(),
            retained_prompt: retained_id.map(|identity| RetainedPrompt {
                identity,
                found: None,
            }),
            latest: None,
        });
    }

    fn capture_replay(&mut self, root: bool, update: &schema::SessionUpdate) -> bool {
        let Some(resuming) = self
            .resuming
            .as_mut()
            .filter(|resume| resume.replaying_history)
        else {
            return false;
        };
        if root {
            let insertion = match update {
                schema::SessionUpdate::ReplayComplete(_) => {
                    resuming.replaying_history = false;
                    None
                }
                schema::SessionUpdate::UserMessage(message) => Some(&message.message_id),
                schema::SessionUpdate::UserMessageChunk(chunk) => Some(&chunk.message_id),
                _ => None,
            };
            if let Some(insertion) = insertion
                && let Some(receipt) = &mut resuming.retained_prompt
                && receipt.identity.matches(insertion)
            {
                receipt.found = Some(insertion.clone());
            }
        }
        true
    }

    fn finish_resume(&mut self) -> bool {
        let Some(Resume {
            latest: Some(snapshot),
            retained_prompt,
            ..
        }) = self.resuming.take()
        else {
            return false;
        };
        if let Some(run) = self.open()
            && matches!(run.delivery, Some(Delivery::Sending | Delivery::Ambiguous))
        {
            // An equal idempotency key alone does not prove retention across
            // adapter processes. Use the persisted message as the receipt.
            run.delivery = Some(
                retained_prompt
                    .and_then(|receipt| receipt.found)
                    .map_or(Delivery::Unconfirmed, Delivery::Accepted),
            );
        }
        self.observe(snapshot);
        true
    }

    pub(super) fn observe(&mut self, update: schema::StateUpdate) {
        if let Some(resuming) = &mut self.resuming {
            if !resuming.replaying_history {
                resuming.latest = Some(update);
            }
            return;
        }
        let next = match &update {
            schema::StateUpdate::Idle(_) => Foreground::Idle,
            schema::StateUpdate::Running(_) => Foreground::Running,
            schema::StateUpdate::RequiresAction(_) => Foreground::RequiresAction,
            _ => Foreground::Unknown,
        };
        self.foreground = next;
        let current_snapshot = next != Foreground::Unknown && self.awaiting_current_snapshot;
        if current_snapshot {
            self.awaiting_current_snapshot = false;
        }
        if next.is_active() {
            self.ensure_active_run();
        } else if let schema::StateUpdate::Idle(idle) = update
            && let Some(run) = &mut self.run
            && !run.settled
            && run.settlement.is_none()
            && (run.observed_active || current_snapshot)
        {
            run.settlement = Some(idle);
        }
    }

    fn ensure_active_run(&mut self) {
        if self.run.as_ref().is_none_or(|run| run.settled) {
            self.run = Some(OpenRun::autonomous(format!(
                "native-{}",
                uuid::Uuid::new_v4()
            )));
        }
        if let Some(run) = &mut self.run {
            run.observed_active = true;
        }
    }

    fn is_active(&self) -> bool {
        self.foreground.is_active()
            || (self.foreground == Foreground::Unknown
                && self.run.as_ref().is_some_and(|run| !run.settled))
    }

    pub(super) fn open(&mut self) -> Option<&mut OpenRun> {
        self.run.as_mut().filter(|run| !run.settled)
    }
}

pub(super) fn cast<T: DeserializeOwned>(source: impl Serialize) -> Result<T, Error> {
    let data = serde_json::to_value(source)
        .map_err(|error| Error::internal_error().data(error.to_string()))?;
    serde_json::from_value(data).map_err(|error| Error::invalid_params().data(error.to_string()))
}

pub(super) async fn set_config(
    cx: &ConnectionTo<Agent>,
    request: v1::SetSessionConfigOptionRequest,
) -> Result<v1::SetSessionConfigOptionResponse, Error> {
    if cx.protocol_version() != Some(ProtocolVersion::V2) {
        return cx.send_request(request).block_task().await;
    }
    let mut params = serde_json::to_value(request)
        .map_err(|error| Error::invalid_params().data(error.to_string()))?;
    if params["value"].is_string() {
        params["type"] = json!("id");
    }
    let request: schema::SetSessionConfigOptionRequest = cast(params)?;
    let reply = cx.send_request(request).block_task().await?;
    let mut projected =
        v1::SetSessionConfigOptionResponse::new(config_options(reply.config_options)?);
    projected.meta = reply.meta.map(cast).transpose()?;
    Ok(projected)
}

#[derive(Default)]
pub(super) struct Session {
    native_id: Mutex<Option<schema::SessionId>>,
    // Consume the launch hint at the first establishment only. A transport
    // recovery inside this worker must not undo later live config changes.
    initial_config_preferences: Mutex<Option<serde_json::Map<String, Value>>>,
    foreground: Mutex<ForegroundRuns>,
    progress: watch::Sender<u64>,
    projection: Mutex<updates::Projection>,
    terminals: Mutex<terminals::Assignments>,
    keeper_tasks: keeper_tasks::KeeperTasks,
    pending: Mutex<Option<PendingPrompt>>,
    retained_goal: Mutex<Option<RetainedGoal>>,
    transport_closed: AtomicBool,
}

pub(super) fn local_transport_loss(error: &Error) -> bool {
    agent_client_protocol::is_incoming_transport_closed(error)
        || agent_client_protocol::is_connection_terminated(error)
}

pub(super) type Prompt =
    Pin<Box<dyn Future<Output = Result<schema::IdleStateUpdate, Error>> + Send>>;

pub(super) struct PendingPrompt {
    pub(super) run_id: String,
    pub(super) command_id: String,
    pub(super) turn_id: Option<String>,
    pub(super) cmid: Option<String>,
    pub(super) prompt: Arc<ActivePrompt>,
    pub(super) completion: Option<oneshot::Sender<Result<String, String>>>,
    pub(super) delegated_goal: bool,
    // A goal owns the Cowboy prompt after its first ACP foreground run has
    // settled. Keep that receipt across continuation turns and reconnects.
    pub(super) first_idle: Option<schema::IdleStateUpdate>,
    pub(super) cancelled: bool,
}

struct RetainedGoal {
    active: bool,
    terminal_reported: bool,
}

impl Session {
    pub(super) fn new(preferences: Option<serde_json::Map<String, Value>>) -> Self {
        Self {
            initial_config_preferences: Mutex::new(
                preferences.filter(|map| {
                    crate::runtime_wire::initial_config_preferences_json(map).is_some()
                }),
            ),
            ..Self::default()
        }
    }

    pub(super) fn take_initial_config_preferences(&self) -> Option<serde_json::Map<String, Value>> {
        self.initial_config_preferences.lock().take()
    }

    pub(super) fn remember_goal_activity(&self, state: &ClientState) {
        let activity = state.activity.lock();
        *self.retained_goal.lock() = Some(RetainedGoal {
            active: activity.native_goal_active,
            terminal_reported: activity.goal_terminal_reported,
        });
    }

    fn restore_goal_activity(&self, state: &ClientState) {
        if let Some(goal) = self.retained_goal.lock().take() {
            // Never replay the old turn marker: the resume snapshot and live
            // updates establish current foreground work. Retain the goal pin
            // until the adapter reports current authority, and keep a terminal
            // report terminal even if the clear reply was lost.
            let mut activity = state.activity.lock();
            activity.native_goal_active = goal.active;
            activity.goal_terminal_reported = goal.terminal_reported;
            activity.goal_clear_requested = goal.active && goal.terminal_reported;
        }
    }

    pub(super) fn establish(&self, id: &schema::SessionId) {
        *self.native_id.lock() = Some(id.clone());
    }

    pub(super) fn begin_resume(&self, request: &mut schema::ResumeSessionRequest, provider: &str) {
        self.establish(&request.session_id);
        let mut foreground = self.foreground.lock();
        let retained_id = foreground
            .open()
            .filter(|run| run.delivery == Some(Delivery::Ambiguous))
            .and_then(|run| run.prompt_key.as_ref())
            .and_then(|key| RetainedMessage::for_prompt(provider, &request.session_id, key));
        if retained_id.is_some() {
            request.replay_from = Some(schema::ReplayFromStart::default().into());
        }
        foreground.begin_resume(retained_id);
    }

    pub(super) fn finish_resume(&self, state: &ClientState) -> Result<(), Error> {
        let mut foreground = self.foreground.lock();
        if !foreground.finish_resume() {
            return Err(
                Error::invalid_request().data("ACP v2 session/resume omitted current state")
            );
        }
        self.publish_foreground(state, &mut foreground);
        drop(foreground);
        self.signal_progress();
        Ok(())
    }

    pub(super) fn resume_target(
        &self,
        sink: &dyn crate::agent_sink::AgentSink,
        session_id: &str,
    ) -> Option<(String, NativeStart)> {
        let native = self.native_id.lock().clone()?;
        let pending = self
            .pending
            .lock()
            .as_ref()
            .map(|pending| pending.run_id.clone());
        let mut foreground = self.foreground.lock();
        // During a goal's idle gap there may be no current native run. During
        // a continuation it has a different ID. Resume the original command.
        let run = pending.or_else(|| foreground.open().map(|run| run.id.clone()))?;
        foreground.disconnected();
        drop(foreground);
        for report in self.terminals.lock().reset_connection() {
            sink.report_worker_tasks(session_id, report);
        }
        if let Some(report) = self.keeper_tasks.invalidate() {
            sink.report_worker_tasks(session_id, report);
        }
        self.transport_closed.store(false, Ordering::Release);
        Some((run, NativeStart::Resume(native.0.to_string())))
    }

    pub(super) fn transport_closed(&self) -> bool {
        self.transport_closed.load(Ordering::Acquire)
    }

    pub(super) fn has_pending(&self) -> bool {
        self.pending.lock().is_some()
    }

    pub(super) fn has_open_run(&self) -> bool {
        self.foreground.lock().open().is_some()
    }

    pub(super) fn mark_cancel_requested(&self) {
        if let Some(pending) = self
            .pending
            .lock()
            .as_mut()
            .filter(|prompt| prompt.delegated_goal)
        {
            pending.cancelled = true;
        }
        if let Some(run) = self.foreground.lock().open() {
            run.cancelled = true;
        }
    }

    pub(super) async fn allow_prompt(&self) -> Result<(), Error> {
        let mut change = self.progress.subscribe();
        while self.has_pending() || self.foreground.lock().open().is_some() {
            change
                .changed()
                .await
                .map_err(|_| Error::internal_error())?;
        }
        Ok(())
    }

    pub(super) fn notification(
        &self,
        state: &ClientState,
        notification: schema::UpdateSessionNotification,
    ) {
        let owner = notification.session_id.0.as_ref();
        let root = self.native_id.lock().as_ref() == Some(&notification.session_id);
        if self
            .foreground
            .lock()
            .capture_replay(root, &notification.update)
        {
            return;
        }
        match notification.update {
            schema::SessionUpdate::StateUpdate(update) => {
                if root || state.subagents.lock().owns(owner) {
                    self.observe_background(state, owner, root, &update);
                }
                if root {
                    self.observe_foreground(state, update);
                }
            }
            schema::SessionUpdate::ReplayComplete(_) => {}
            schema::SessionUpdate::Other(update)
                if root && update.session_update == keeper_tasks::UPDATE =>
            {
                self.keeper_tasks.observe(
                    state,
                    owner,
                    update.fields.get("report").unwrap_or(&Value::Null),
                );
            }
            update => {
                if state.provider_id == "codex"
                    && !state.sink.session_is_managed_read_only(&state.session_id)
                    && let schema::SessionUpdate::TerminalUpdate(terminal) = &update
                    && (root || state.subagents.lock().owns(owner))
                    && let Some(report) = self.terminals.lock().announce(owner, terminal)
                {
                    state.sink.report_worker_tasks(&state.session_id, report);
                }
                let child_report = match &update {
                    schema::SessionUpdate::SubagentUpdate(child) => {
                        child.state.as_opt_ref().map(|report| {
                            let report = report.cloned().unwrap_or_else(|| {
                                schema::StateUpdate::Unknown(schema::UnknownStateUpdate::new())
                            });
                            (child.session_id.clone(), report)
                        })
                    }
                    _ => None,
                };
                for update in self.projection.lock().normalize(owner, update) {
                    match cast::<v1::SessionUpdate>(&update) {
                        Ok(update) => {
                            let foreground =
                                matches!(update, v1::SessionUpdate::SessionInfoUpdate(_))
                                    .then(|| self.foreground.lock().is_active());
                            super::handle_session_notification_with_foreground(
                                state,
                                &v1::SessionNotification::new(v1::SessionId::new(owner), update),
                                foreground,
                            );
                        }
                        Err(error) => {
                            tracing::warn!(%error, "could not project ACP v2 update to ACP v1");
                            if root {
                                state.sink.push(&state.session_id, Event::Update { update });
                            } else if state.subagents.lock().owns(owner) {
                                state
                                    .sink
                                    .observe_subagent(&state.session_id, owner, update);
                            }
                        }
                    }
                }
                if let Some((child, report)) = child_report
                    && state.subagents.lock().owns(&child.0)
                {
                    self.observe_background(state, &child.0, false, &report);
                }
            }
        }
    }

    fn observe_background(
        &self,
        state: &ClientState,
        owner: &str,
        root: bool,
        update: &schema::StateUpdate,
    ) {
        if !self.keeper_tasks.supported() {
            let report = self.terminals.lock().observe(owner, update.background());
            if let Some(report) = report {
                state.sink.report_worker_tasks(&state.session_id, report);
            }
        }
        updates::background(state, owner, root, update);
    }

    pub(super) async fn cancel_terminal(
        &self,
        state: &ClientState,
        cx: &ConnectionTo<Agent>,
        target: &crate::runtime_wire::worker_task::TerminalTarget,
    ) -> &'static str {
        let root = self
            .native_id
            .lock()
            .as_ref()
            .is_some_and(|id| *id.0 == target.owner);
        if state.sink.session_is_managed_read_only(&state.session_id) || self.transport_closed() {
            return "not_delivered";
        }
        if root && self.keeper_tasks.supported() {
            return self.keeper_tasks.cancel(cx, target).await;
        }
        if state.provider_id != "codex" || (!root && !state.subagents.lock().owns(&target.owner)) {
            return "not_delivered";
        }
        let Some(report) = self.terminals.lock().take(target) else {
            return "not_delivered";
        };
        state.sink.report_worker_tasks(&state.session_id, report);
        let request = schema::CancelTerminalRequest::new(
            schema::SessionId::new(target.owner.as_str()),
            schema::TerminalId::new(target.terminal_id.as_str()),
        );
        match cx.send_request(request).block_task().await {
            Ok(_) => "delivered",
            Err(error) if local_transport_loss(&error) => "unknown",
            Err(error) => {
                tracing::debug!(%error, "adapter refused ACP terminal cancellation");
                "not_delivered"
            }
        }
    }

    fn observe_foreground(&self, state: &ClientState, update: schema::StateUpdate) {
        let mut foreground = self.foreground.lock();
        foreground.observe(update);
        if foreground.resuming.is_some() {
            return;
        }
        self.publish_foreground(state, &mut foreground);
        drop(foreground);
        self.signal_progress();
    }

    fn publish_foreground(&self, state: &ClientState, foreground: &mut ForegroundRuns) {
        self.capture_goal_prompt_idle(foreground);
        let autonomous = foreground
            .open()
            .is_some_and(|run| run.prompt_key.is_none());
        let active = foreground.is_active();
        {
            let mut activity = state.activity.lock();
            let previous = activity.status();
            let native_busy = active || activity.native_goal_turn.is_some();
            if activity.native_busy != native_busy {
                activity.native_busy = native_busy;
                activity.goal_control.changed.notify_one();
            }
            let status = activity.status();
            if previous != status {
                state.sink.set_status(&state.session_id, status, None);
            }
        }
        if autonomous && active {
            // A delegated continuation is still owned by the original Cowboy
            // command, even though ACP accounts for its own foreground cycle.
            if !self.has_pending() {
                let cycle = foreground.open().map(|run| run.id.as_str());
                super::update_native_cycle(state, cycle);
            }
        } else if autonomous {
            let settlement = foreground.open().and_then(OpenRun::take_settlement);
            if let Some(idle) = settlement {
                super::update_native_cycle(state, None);
                super::prompt_finish::settle_v2_autonomous(state, &idle);
            }
        }
    }

    fn capture_goal_prompt_idle(&self, foreground: &mut ForegroundRuns) {
        let mut pending = self.pending.lock();
        if let Some(prompt) = pending
            .as_mut()
            .filter(|prompt| prompt.delegated_goal && prompt.first_idle.is_none())
            && let Some(run) = foreground.open().filter(|run| run.id == prompt.run_id)
            && let Some(idle) = run.take_settlement()
        {
            prompt.first_idle = Some(idle);
            if foreground.foreground.is_active() {
                foreground.ensure_active_run();
            }
        }
    }

    fn signal_progress(&self) {
        self.progress
            .send_modify(|value| *value = value.wrapping_add(1));
    }

    pub(super) fn send_prompt(
        self: &Arc<Self>,
        cx: &ConnectionTo<Agent>,
        prompt: v1::PromptRequest,
        pending: PendingPrompt,
    ) -> Result<(RequestCancellationHandle, Prompt), Error> {
        let key = prompt_key(&pending.command_id);
        let run_id = pending.run_id.clone();
        *self.pending.lock() = Some(pending);
        let mut request: schema::PromptRequest = cast(prompt)?;
        request.idempotency_key = Some(key.clone());
        self.foreground
            .lock()
            .start_prompt(OpenRun::prompt(run_id.clone(), key))?;
        let sent = cx.send_request(request);
        let cancel = sent.cancellation_handle();
        let runtime = Arc::clone(self);
        let future = async move {
            let response = match sent.block_task().await {
                Ok(response) => response,
                Err(error) => {
                    let mut foreground = runtime.foreground.lock();
                    if local_transport_loss(&error) {
                        foreground.disconnected();
                        runtime.transport_closed.store(true, Ordering::Release);
                    } else {
                        foreground.run = None;
                    }
                    return Err(error);
                }
            };
            runtime
                .foreground
                .lock()
                .accepted(&run_id, response.message_id);
            runtime.wait_for_idle(&run_id).await
        };
        Ok((cancel, Box::pin(future)))
    }

    pub(super) async fn wait_for_idle(
        &self,
        run_id: &str,
    ) -> Result<schema::IdleStateUpdate, Error> {
        let mut progress = self.progress.subscribe();
        loop {
            let outcome = {
                let mut foreground = self.foreground.lock();
                self.capture_goal_prompt_idle(&mut foreground);
                if let Some(idle) = self
                    .pending
                    .lock()
                    .as_ref()
                    .filter(|prompt| prompt.run_id == run_id)
                    .and_then(|prompt| prompt.first_idle.clone())
                {
                    return Ok(idle);
                }
                let run = foreground
                    .open()
                    .filter(|run| run.id == run_id)
                    .ok_or_else(|| {
                        Error::invalid_request()
                            .data("ACP foreground run changed before settlement")
                    })?;
                run.take_settlement()
            };
            if let Some(idle) = outcome {
                return Ok(idle);
            }
            progress
                .changed()
                .await
                .map_err(|_| Error::internal_error())?;
        }
    }

    pub(super) async fn finish_prompt(
        &self,
        state: &ClientState,
        cx: &ConnectionTo<Agent>,
        id: &v1::SessionId,
        mut result: super::PromptWait<Result<schema::IdleStateUpdate, Error>>,
        cancellation: &mut watch::Receiver<u64>,
        generation: u64,
    ) {
        let (delegated_goal, previously_cancelled) = self
            .pending
            .lock()
            .as_ref()
            .map_or((false, false), |prompt| {
                (prompt.delegated_goal, prompt.cancelled)
            });
        result.cancelled |= previously_cancelled || *cancellation.borrow_and_update() != generation;
        if result
            .response
            .as_ref()
            .err()
            .is_some_and(local_transport_loss)
            && !result.recycled
        {
            if result.cancelled {
                self.mark_cancel_requested();
            }
            // No clear or settlement on a lost transport: resume the same
            // pending command, including its goal's autonomous continuations.
            return;
        }
        let completed = result.response.as_ref().is_ok_and(|idle| {
            matches!(idle.stop_reason, Some(schema::StopReason::EndTurn))
                // A resumed idle snapshot intentionally omits stopReason.
                // A still-active goal, not that omission, owns continuation.
                || (idle.stop_reason.is_none() && state.activity.lock().native_goal_active)
        });
        if delegated_goal && !result.cancelled && !result.recycled && completed {
            result.cancelled |=
                background_tasks::wait_delegated_goal(state, cancellation, generation).await;
        }
        result.cancelled |= *cancellation.borrow_and_update() != generation;
        background_tasks::clear_finished_goal(
            state,
            cx,
            id,
            result.cancelled || result.recycled || (delegated_goal && !completed),
        )
        .await;
        result.cancelled |= *cancellation.borrow_and_update() != generation;
        self.settle(state, result);
    }

    fn settle(
        &self,
        state: &ClientState,
        result: super::PromptWait<Result<schema::IdleStateUpdate, Error>>,
    ) {
        if let Some(pending) = self.pending.lock().take() {
            prompt_finish::settle_v2_response(
                prompt_finish::PromptSettlementContext {
                    state,
                    prompt: &pending.prompt,
                    sink: state.sink.as_ref(),
                    sid: &state.session_id,
                    provider: &state.provider_id,
                    service_auth_projected: state.service_auth_projected,
                    prompt_turn_id: pending.turn_id.as_deref(),
                    cmid: pending.cmid.as_deref(),
                    completion: pending.completion,
                    retries: 0,
                    cancelled_during_retry: pending.delegated_goal && result.cancelled,
                    recycled_by_watchdog: result.recycled,
                    backoff_failure: result.backoff,
                    usage_refresh: None,
                },
                result.response,
            );
        }
        self.signal_progress();
    }

    pub(super) fn restore_prompt(
        self: &Arc<Self>,
        state: &Arc<ClientState>,
        cx: &ConnectionTo<Agent>,
        id: &v1::SessionId,
    ) -> Result<(), Error> {
        let (run_id, cancelled) = {
            let pending = self.pending.lock();
            let Some(context) = pending.as_ref() else {
                state.set_status(crate::agent_model::Status::Running, None);
                return Ok(());
            };
            *state.active_prompt.lock() = Some(Arc::clone(&context.prompt));
            (context.run_id.clone(), context.cancelled)
        };
        *state.last_progress.lock() = std::time::Instant::now();
        state.set_status(crate::agent_model::Status::Busy, None);
        let runtime = Arc::clone(self);
        let state = Arc::clone(state);
        let connection = cx.clone();
        let id = id.clone();
        let mut cancellation = state.prompt_cancellation.subscribe();
        let generation = *cancellation.borrow_and_update();
        cx.spawn(async move {
            if cancelled {
                background_tasks::cancel_session(&state, &connection, &id, Some(&runtime)).await;
            }
            let result = super::await_prompt_with_idle_watchdog(
                runtime.wait_for_idle(&run_id),
                &connection,
                &id,
                &state,
                &mut cancellation,
                generation,
            )
            .await;
            runtime
                .finish_prompt(
                    &state,
                    &connection,
                    &id,
                    result,
                    &mut cancellation,
                    generation,
                )
                .await;
            Ok(())
        })?;
        Ok(())
    }
}

#[cfg(test)]
#[path = "acp_v2/tests.rs"]
mod tests;
