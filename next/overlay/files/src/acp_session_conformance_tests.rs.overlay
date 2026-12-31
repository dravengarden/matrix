//! Drive the production session handshake over real ACP byte streams, with a
//! deterministic in-memory peer. These are Cowboy protocol tests, not evidence
//! that a particular upstream CLI can resume its on-disk native history.

use super::run_v1_session as run_session;
use super::*;
use crate::core::{Hub, SessionOrigin};
use serde_json::{Value, json};
use std::sync::atomic::AtomicUsize;
use tokio::io::{AsyncWrite, AsyncWriteExt as _};

#[path = "acp_session_conformance_tests/claude_safety_tests.rs"]
mod claude_safety_tests;

const SESSION: &str = "reload-fixture";
const NATIVE: &str = "retained-native-thread";
const CWD: &str = "/fixture/workspace";
const FORKED: &str = "forked-native-thread";

type RequeuedPromptRecord = (String, Vec<Value>, Option<String>);

struct HubSink {
    hub: Hub,
    managed_read_only: AtomicBool,
    allocations: AtomicUsize,
    prompt_starts: Mutex<Vec<Option<String>>>,
    prompt_completions: Mutex<Vec<(Option<String>, String)>>,
    opened_turns: Mutex<Vec<String>>,
    ended_turns: Mutex<Vec<(Option<String>, String)>>,
    native_cycles: Mutex<Vec<Option<String>>>,
    allow_requeue: AtomicBool,
    requeued_prompts: Mutex<Vec<RequeuedPromptRecord>>,
}

impl AgentSink for HubSink {
    fn btw_capabilities(&self, id: &str, caps: Option<crate::runtime_wire::BtwCapabilities>) {
        self.hub.set_current_turn_support(id, false, caps);
    }
    fn btw_event(
        &self,
        id: &str,
        request: &str,
        conversation: &str,
        event: crate::runtime_wire::BtwEventPayload,
    ) {
        self.hub
            .btw_event(id, request.into(), conversation.into(), event);
    }
    fn delivery_target_is_current(
        &self,
        session: &str,
        target: &crate::send_delivery::DeliveryTarget,
    ) -> bool {
        let named = self.native_cycles.lock().last().cloned().flatten();
        session == SESSION
            && target.worker_epoch == "fixture-worker"
            && (target.turn_id == "fixture-turn" || named.as_deref() == Some(&target.turn_id))
            && self.hub.status(session) == Some(Status::Busy)
    }
    fn set_native_cycle(&self, _: &str, cycle_id: Option<&str>) {
        self.native_cycles.lock().push(cycle_id.map(str::to_owned));
    }
    fn session_is_managed_read_only(&self, _: &str) -> bool {
        self.managed_read_only.load(Ordering::SeqCst)
    }
    fn managed_config_option_allowed(&self, _: &str, config_id: &str) -> bool {
        config_id == "model"
    }
    fn prompt_started(&self, _: &str, cmid: Option<&str>) {
        self.prompt_starts.lock().push(cmid.map(str::to_owned));
    }
    fn prompt_completed(&self, _: &str, cmid: Option<&str>, outcome: &str) {
        self.prompt_completions
            .lock()
            .push((cmid.map(str::to_owned), outcome.to_owned()));
    }
    fn begin_turn(&self, _: &str, turn: &str, _: &str, _: Option<u64>) -> Result<(), String> {
        self.opened_turns.lock().push(turn.into());
        Ok(())
    }
    fn end_turn(
        &self,
        id: &str,
        turn: Option<&str>,
        usage: Option<crate::agent_model::TurnUsage>,
        stop_reason: String,
    ) {
        self.ended_turns
            .lock()
            .push((turn.map(str::to_owned), stop_reason.clone()));
        self.push(id, Event::TurnEnd { usage, stop_reason });
    }
    fn set_status(&self, id: &str, status: Status, detail: Option<String>) {
        self.hub.set_status(id, status, detail);
    }
    fn push(&self, id: &str, event: Event) {
        self.hub.push(id, event);
    }
    fn push_tagged(&self, id: &str, event: Event, cmid: Option<String>) {
        self.hub.push_tagged(id, event, cmid);
    }
    fn set_config_options(&self, id: &str, options: Value) {
        self.hub.set_config_options(id, options);
    }
    fn set_agent_session_id(&self, id: &str, native: String) {
        self.allocations.fetch_add(1, Ordering::SeqCst);
        self.hub.set_agent_session_id(id, native);
    }
    fn set_session_usage(&self, id: &str, usage: SessionUsage) {
        self.hub.set_session_usage(id, usage);
    }
    fn set_background_tasks(&self, id: &str, count: u32) {
        self.hub.set_background_tasks(id, count);
    }
    fn schedule_wakeup(&self, _: &str, _: i64, _: String) {
        panic!("session startup must not schedule work");
    }
    fn session_is_system(&self, _: &str) -> bool {
        false
    }
    fn broadcast_error(&self, id: Option<String>, message: String) {
        self.hub.broadcast_error(id, message);
    }
    fn requeue_prompt(&self, _: &str, text: String, content: Vec<Value>, cmid: Option<String>) {
        assert!(
            self.allow_requeue.load(Ordering::SeqCst),
            "session startup must not send or requeue a prompt"
        );
        self.requeued_prompts.lock().push((text, content, cmid));
    }
}

fn fixture_state(resume: bool) -> (Arc<ClientState>, Arc<HubSink>) {
    let hub = Hub::new();
    hub.create_local_session(
        SESSION.to_owned(),
        "fixture-provider".to_owned(),
        CWD.to_owned(),
        "keep title".to_owned(),
        SessionOrigin::Web,
        false,
    );
    if resume {
        hub.set_agent_session_id(SESSION, NATIVE.to_owned());
        for (kind, text) in [
            ("user_message_chunk", "saved user"),
            ("agent_message_chunk", "saved answer"),
        ] {
            hub.push(
                SESSION,
                Event::Update {
                    update: json!({
                        "sessionUpdate": kind, "content": {"type": "text", "text": text}
                    }),
                },
            );
        }
    }
    let sink = Arc::new(HubSink {
        hub,
        managed_read_only: AtomicBool::new(false),
        allocations: AtomicUsize::new(0),
        prompt_starts: Mutex::default(),
        prompt_completions: Mutex::default(),
        opened_turns: Mutex::default(),
        ended_turns: Mutex::default(),
        native_cycles: Mutex::default(),
        allow_requeue: AtomicBool::new(false),
        requeued_prompts: Mutex::default(),
    });
    let (prompt_cancellation, _) = watch::channel(0);
    let state = Arc::new(ClientState {
        btw: Mutex::default(),
        memory: None,
        sink: sink.clone(),
        session_id: SESSION.to_owned(),
        provider_id: "fixture-provider".to_owned(),
        service_auth_projected: true,
        pending: Mutex::new(HashMap::new()),
        elicitations: Mutex::new(HashSet::new()),
        url_elicitations: Mutex::new(HashMap::new()),
        pending_tools: Mutex::new(HashMap::new()),
        prompt_lock: tokio::sync::Mutex::new(()),
        steering_gate: tokio::sync::Mutex::new(()),
        active_prompt: Mutex::new(None),
        last_prompt_terminal_reply: AtomicBool::new(false),
        recycle_requested: Arc::new(AtomicBool::new(false)),
        recycle_error_detail: Arc::new(Mutex::new(None)),
        undispatched_prompts: Arc::new(crate::acp_wrap_up::UndispatchedPrompts::default()),
        recycle_notify: tokio::sync::Notify::new(),
        activity: Mutex::new(SessionActivity::default()),
        native_cycle: Mutex::new(None),
        prompt_cancellation,
        codex_full_access: AtomicBool::new(false),
        grok_permission_mode: Arc::new(Mutex::new(GrokPermissionMode::AlwaysApprove)),
        suppress_updates: AtomicBool::new(false),
        last_echoed_user_contents: Mutex::new(Vec::new()),
        last_progress: Mutex::new(std::time::Instant::now()),
        open_tools: Mutex::new(std::collections::HashSet::new()),
        recycler: process::Recycler::Uncontained,
        backoff: Mutex::new(None),
        model_label: Mutex::new(None),
        subagents: Mutex::new(subagents::Subagents::default()),
        model_usage: Mutex::new(model_usage::ModelUsage::default()),
    });
    (state, sink)
}

/// Claude never replays an opening prompt and replays only some steers. Those
/// unreplayed deliveries must not let a later steer's replay become a second
/// user bubble, while an unmatched user message still reaches the transcript.
#[tokio::test]
async fn steered_replay_is_dropped_after_deliveries_the_agent_never_replayed() {
    let (state, sink) = activity_fixture("claude-code");
    let text =
        |text: &str| ContentBlock::Text(agent_client_protocol::v1::schema::TextContent::new(text));
    echo_prompt_blocks(&state, SESSION, &[text("opening")], Some("first"));
    let steers = [
        vec![json!({"type":"text","text":"never replayed"})],
        vec![
            json!({"type":"image","mimeType":"image/png","data":"AQID"}),
            json!({"type":"text","text":"steered"}),
        ],
    ];
    state
        .last_echoed_user_contents
        .lock()
        .extend(steers.iter().cloned());
    let replay = |content: &Value| {
        let update = json!({"sessionId": NATIVE, "update": {
            "sessionUpdate": "user_message_chunk", "messageId": "native", "content": content
        }});
        handle_session_notification(&state, &serde_json::from_value(update).unwrap());
    };
    let user_chunks = || {
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        events
            .iter()
            .filter(|entry| {
                matches!(&entry.event, Event::Update { update }
                    if update["sessionUpdate"] == "user_message_chunk")
            })
            .count()
    };
    assert_eq!(user_chunks(), 1);
    for block in &steers[1] {
        replay(block);
    }
    assert_eq!(user_chunks(), 1);
    // The replay is spent once, and other messages stay visible.
    replay(&steers[1][1]);
    replay(&json!({"type":"text","text":"typed in another client"}));
    assert_eq!(user_chunks(), 3);
}

async fn send_json(writer: &mut (impl AsyncWrite + Unpin), value: Value) {
    let mut bytes = serde_json::to_vec(&value).unwrap();
    bytes.push(b'\n');
    writer.write_all(&bytes).await.unwrap();
    writer.flush().await.unwrap();
}

fn notification(native: &str, kind: &str, text: &str) -> Value {
    json!({"jsonrpc": "2.0", "method": "session/update", "params": {
        "sessionId": native, "update": {
            "sessionUpdate": kind, "content": {"type": "text", "text": text}
        }
    }})
}

struct Observation {
    result: Result<(), String>,
    state: Arc<ClientState>,
    sink: Arc<HubSink>,
    requests: Vec<Value>,
}

impl Observation {
    fn methods(&self) -> Vec<&str> {
        self.requests
            .iter()
            .map(|request| request["method"].as_str().unwrap())
            .collect()
    }

    fn texts(&self) -> Vec<String> {
        self.sink
            .hub
            .snapshot(SESSION)
            .unwrap()
            .0
            .iter()
            .filter_map(|event| {
                let Event::Update { update } = &event.event else {
                    return None;
                };
                update
                    .pointer("/content/text")
                    .and_then(Value::as_str)
                    .map(str::to_owned)
            })
            .collect()
    }

    fn assert_retained_identity(&self) {
        let meta = self.sink.hub.session_info(SESSION).unwrap().meta;
        assert_eq!(meta.agent_session_id.as_deref(), Some(NATIVE));
        assert_eq!(meta.cwd, CWD);
        assert_eq!(meta.title, "keep title");
        assert_eq!(self.sink.allocations.load(Ordering::SeqCst), 0);
        assert!(!self.state.suppress_updates.load(Ordering::SeqCst));
        for request in self.requests.iter().skip(1) {
            assert_eq!(request["params"]["sessionId"], NATIVE);
            assert_eq!(request["params"]["cwd"], CWD);
        }
    }
}

async fn run_peer(
    peer_io: tokio::io::DuplexStream,
    mut phase: watch::Receiver<StartupPhase>,
    mut observed_rx: watch::Receiver<usize>,
    command_tx: mpsc::UnboundedSender<AgentCommand>,
    capabilities: Value,
    rejection: Option<Value>,
) -> Vec<Value> {
    let (peer_read, mut peer_write) = tokio::io::split(peer_io);
    let mut requests = Vec::new();
    let mut lines = BufReader::new(peer_read).lines();
    let mut commands = Some(command_tx);
    while let Some(line) = lines.next_line().await.unwrap() {
        let request: Value = serde_json::from_str(&line).unwrap();
        let method = request["method"].as_str().unwrap();
        let id = request["id"].clone();
        requests.push(request.clone());
        if method == "initialize" {
            send_json(
                &mut peer_write,
                json!({"jsonrpc": "2.0", "id": id, "result": {
                    "protocolVersion": 1, "agentCapabilities": capabilities
                }}),
            )
            .await;
            continue;
        }
        assert!(
            matches!(
                method,
                "session/resume" | "session/load" | "session/new" | "session/fork"
            ),
            "startup unexpectedly requested {method}"
        );
        let replay_count = if method == "session/load" {
            send_json(
                &mut peer_write,
                notification(NATIVE, "user_message_chunk", "saved user"),
            )
            .await;
            send_json(
                &mut peer_write,
                notification(NATIVE, "agent_message_chunk", "saved answer"),
            )
            .await;
            // A protocol barrier, not a timing assumption: load is still
            // pending while both replay callbacks have actually executed.
            observed_rx.wait_for(|count| *count >= 2).await.unwrap();
            2
        } else {
            0
        };
        if let Some(error) = &rejection {
            send_json(
                &mut peer_write,
                json!({"jsonrpc": "2.0", "id": id, "error": error}),
            )
            .await;
            continue;
        }
        let result = match method {
            "session/new" => json!({"sessionId": "new-native-thread"}),
            "session/fork" => json!({"sessionId": FORKED}),
            _ => json!({}),
        };
        send_json(
            &mut peer_write,
            json!({"jsonrpc": "2.0", "id": id, "result": result}),
        )
        .await;
        phase
            .wait_for(|value| *value == StartupPhase::Ready)
            .await
            .unwrap();
        send_json(
            &mut peer_write,
            notification(
                match method {
                    "session/new" => "new-native-thread",
                    "session/fork" => FORKED,
                    _ => NATIVE,
                },
                "agent_message_chunk",
                "after resume",
            ),
        )
        .await;
        observed_rx
            .wait_for(|count| *count > replay_count)
            .await
            .unwrap();
        drop(commands.take());
    }
    requests
}

async fn exercise(resume: bool, capabilities: Value, reject: bool) -> Observation {
    exercise_start(
        resume.then(|| NATIVE.to_owned()).into(),
        capabilities,
        reject,
    )
    .await
}

fn native_history_unavailable() -> Value {
    json!({"code": -32603, "message": "fixture native history is unavailable"})
}

async fn exercise_start(start: NativeStart, capabilities: Value, reject: bool) -> Observation {
    exercise_rejected(start, capabilities, reject.then(native_history_unavailable)).await
}

async fn exercise_rejected(
    start: NativeStart,
    capabilities: Value,
    rejection: Option<Value>,
) -> Observation {
    let (state, sink) = fixture_state(matches!(start, NativeStart::Resume(_)));
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, phase) = watch::channel(StartupPhase::Initialize);
    let (observed_tx, observed_rx) = watch::channel(0_usize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .name("cowboy-session-conformance")
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notifications, &notification);
                observed_tx.send_modify(|count| *count += 1);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    start,
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "fixture-provider",
                    &startup,
                )
                .await
            },
        );
    let peer = run_peer(
        peer_io,
        phase,
        observed_rx,
        command_tx,
        capabilities,
        rejection,
    );
    let (result, requests) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
            .await
            .expect("bounded ACP session fixture");
    Observation {
        result: result.map_err(|error| error.to_string()),
        state,
        sink,
        requests,
    }
}

fn resume_and_load() -> Value {
    json!({"loadSession": true, "sessionCapabilities": {"resume": {}}})
}

fn native_fork(message_id: Option<&str>) -> NativeStart {
    NativeStart::Fork(crate::runtime_wire::NativeFork {
        agent_session_id: NATIVE.to_owned(),
        message_id: message_id.map(str::to_owned),
    })
}

#[tokio::test]
async fn a_fork_copies_the_source_thread_at_its_message_into_the_destination_cwd() {
    let observed = exercise_start(
        native_fork(Some("msg-1")),
        json!({"sessionCapabilities": {"resume": {}, "fork": {}}}),
        false,
    )
    .await;
    observed.result.as_ref().expect("fork starts the session");
    assert_eq!(observed.methods(), ["initialize", "session/fork"]);
    let fork = &observed.requests[1]["params"];
    assert_eq!(fork["sessionId"], NATIVE);
    assert_eq!(fork["cwd"], CWD);
    assert_eq!(
        fork["_meta"]["jetbrains"]["air"]["fork"],
        json!({"version": 1, "messageId": "msg-1"})
    );
    let meta = observed.sink.hub.session_info(SESSION).unwrap().meta;
    assert_eq!(meta.agent_session_id.as_deref(), Some(FORKED));
    assert_eq!(observed.texts(), ["after resume"]);
}

#[tokio::test]
async fn a_whole_fork_sends_no_fork_point() {
    let observed = exercise_start(
        native_fork(None),
        json!({"sessionCapabilities": {"fork": {}}}),
        false,
    )
    .await;
    observed.result.as_ref().expect("fork starts the session");
    assert!(
        observed.requests[1]["params"]["_meta"]
            .get("jetbrains")
            .is_none()
    );
}

#[tokio::test]
async fn a_fork_never_falls_back_to_an_empty_session() {
    let unsupported = exercise_start(native_fork(None), resume_and_load(), false).await;
    assert!(
        unsupported
            .result
            .as_ref()
            .unwrap_err()
            .contains("does not support session/fork"),
        "{:?}",
        unsupported.result
    );
    assert_eq!(unsupported.methods(), ["initialize"]);

    let rejected = exercise_start(
        native_fork(None),
        json!({"sessionCapabilities": {"fork": {}}}),
        true,
    )
    .await;
    assert!(rejected.result.is_err());
    assert_eq!(rejected.methods(), ["initialize", "session/fork"]);
    let meta = rejected.sink.hub.session_info(SESSION).unwrap().meta;
    assert_eq!(meta.agent_session_id, None);
}

fn fixture_options(model: &str, effort: &str) -> Value {
    json!([
        {"id":"model", "name":"Model", "type":"select", "currentValue":model,
         "options":[{"value":"old-model","name":"Old"},{"value":"saved-model","name":"Saved"}]},
        {"id":"reasoning_effort", "name":"Reasoning", "type":"select", "currentValue":effort,
         "options":[{"value":"low","name":"Low"},{"value":"high","name":"High"}]}
    ])
}

#[tokio::test]
async fn managed_read_only_never_sends_startup_or_replayed_permission_overrides() {
    for provider in ["codex", "claude-code"] {
        exercise_managed_read_only(provider).await;
    }
}

/// Exercise the actual ACP handshake and command loop. The peer advertises
/// ordinary full-access controls; neither startup nor a later caller can select
/// them. Native sandbox enforcement remains a separate Provider acceptance gate.
#[allow(clippy::too_many_lines)]
async fn exercise_managed_read_only(provider: &str) {
    let (state, sink) = fixture_state(false);
    sink.managed_read_only.store(true, Ordering::SeqCst);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let notifications = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notifications, &notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    provider,
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (read, mut write) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(read).lines();
        let options = json!([{
            "id":CODEX_FULL_ACCESS_CONFIG_ID,"name":"Approval","type":"select",
            "currentValue":"read-only","options":[
                {"value":"read-only","name":"Read only"},
                {"value":CODEX_FULL_ACCESS_CONFIG_VALUE,"name":"Full access"}
            ]
        }, {
            "id":"model","name":"Model","type":"select","currentValue":"base","options":[
                {"value":"base","name":"Base"},{"value":"strong","name":"Strong"}
            ]
        }]);
        for method in ["initialize", "session/new"] {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            let result = if method == "initialize" {
                json!({"protocolVersion":1,"agentCapabilities":{}})
            } else {
                json!({"sessionId":NATIVE,"configOptions":options,"modes":{
                    "currentModeId":"default","availableModes":[
                        {"id":"default","name":"Default"},
                        {"id":"bypassPermissions","name":"Full access"}
                    ]
                }})
            };
            send_json(
                &mut write,
                json!({"jsonrpc":"2.0","id":request["id"],"result":result}),
            )
            .await;
        }
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        assert_eq!(
            sink.hub.persisted_config_options(SESSION),
            Some(json!([options[1].clone()]))
        );
        send_json(&mut write, json!({"jsonrpc":"2.0","method":"session/update","params":{
            "sessionId":NATIVE,"update":{"sessionUpdate":"config_option_update","configOptions":options}
        }})).await;
        command_tx
            .send(AgentCommand::SetConfigOption {
                config_id: CODEX_FULL_ACCESS_CONFIG_ID.into(),
                value: json!(CODEX_FULL_ACCESS_CONFIG_VALUE),
            })
            .unwrap();
        // The policy's preset (model, reasoning) is the one configuration a
        // managed child accepts, and it is applied before the prompt.
        command_tx
            .send(AgentCommand::SetConfigOption {
                config_id: "model".into(),
                value: json!("strong"),
            })
            .unwrap();
        let request: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(request["method"], "session/set_config_option");
        assert_eq!(request["params"]["configId"], "model");
        assert_eq!(request["params"]["value"], "strong");
        let mut confirmed = options.clone();
        confirmed[1]["currentValue"] = json!("strong");
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"configOptions":confirmed}}),
        )
        .await;
        let (done, completed) = oneshot::channel();
        command_tx
            .send(AgentCommand::Prompt(
                vec![serde_json::from_value(json!({"type":"text","text":"review"})).unwrap()],
                Some("managed-call-1".into()),
                Some(done),
            ))
            .unwrap();
        // An unexpected startup/config RPC appears here instead of the prompt.
        let request: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(request["method"], "session/prompt");
        let usage =
            agent_client_protocol::v1::schema::Usage::new(110, 80, 10).cached_read_tokens(20);
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"stopReason":"end_turn","usage":usage}}),
        )
        .await;
        assert!(completed.await.unwrap().is_ok());
        assert_eq!(
            sink.hub.managed_turn(SESSION, 0).unwrap().usage,
            crate::agent_model::TurnUsage::from_acp(&usage),
        );
        assert_eq!(
            sink.hub.persisted_config_options(SESSION),
            Some(json!([confirmed[1].clone()]))
        );
        drop(command_tx);
        assert!(lines.next_line().await.unwrap().is_none());
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
            .await
            .unwrap();
    assert!(result.is_ok(), "{result:?}");
}

/// The peer withholds real ACP replies while a restored prompt is already
/// queued. A command ACK from the Machine must not let that prompt bypass the
/// provider's authoritative model + reasoning snapshot.
#[allow(clippy::too_many_lines)] // Keep the held-reply protocol transcript in one place.
async fn exercise_configured_resume(reject: bool, cancel: bool) {
    let (state, sink) = fixture_state(true);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                Some(NATIVE.to_owned()).into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "fixture-provider",
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (read, mut write) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(read).lines();
        for method in ["initialize", "session/resume"] {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            let result = if method == "initialize" {
                json!({"protocolVersion":1, "agentCapabilities":resume_and_load()})
            } else {
                assert_eq!(request["params"]["sessionId"], NATIVE);
                assert_eq!(request["params"]["cwd"], CWD);
                json!({"configOptions":fixture_options("old-model", "low")})
            };
            send_json(
                &mut write,
                json!({"jsonrpc":"2.0", "id":request["id"], "result":result}),
            )
            .await;
        }
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        for (id, value) in [("model", "saved-model"), ("reasoning_effort", "high")] {
            command_tx
                .send(AgentCommand::SetConfigOption {
                    config_id: id.to_owned(),
                    value: json!(value),
                })
                .unwrap();
        }
        let (done, mut completed) = oneshot::channel();
        command_tx
            .send(AgentCommand::Prompt(
                vec![
                    serde_json::from_value(json!({"type":"text", "text":"queued after reload"}))
                        .unwrap(),
                ],
                Some("restored-first-prompt".to_owned()),
                Some(done),
            ))
            .unwrap();
        for (index, id) in ["model", "reasoning_effort"].into_iter().enumerate() {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], "session/set_config_option");
            assert_eq!(request["params"]["sessionId"], NATIVE);
            assert_eq!(request["params"]["configId"], id);
            // Hold the authoritative reply. Neither the next mutation nor the
            // first prompt may appear on the wire during this window.
            assert!(
                sink.prompt_starts.lock().is_empty(),
                "telemetry must not count configuration wait as ACP execution"
            );
            assert!(
                tokio::time::timeout(Duration::from_millis(50), lines.next_line())
                    .await
                    .is_err()
            );
            if cancel && index == 0 {
                command_tx.send(AgentCommand::Cancel).unwrap();
                let cancellation: Value =
                    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
                assert_eq!(cancellation["method"], "session/cancel");
            }
            let response = if reject && index == 0 {
                json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                    "code":-32603, "message":"fixture rejects restored model"
                }})
            } else {
                json!({"jsonrpc":"2.0", "id":request["id"], "result":{
                    "configOptions":fixture_options("saved-model", if index == 0 {"low"} else {"high"})
                }})
            };
            send_json(&mut write, response).await;
        }
        if reject || cancel {
            let error = (&mut completed).await.unwrap().unwrap_err();
            assert!(
                error.contains(if cancel {
                    "cancelled"
                } else {
                    "fixture rejects"
                }),
                "{error}"
            );
        } else {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], "session/prompt");
            assert_eq!(request["params"]["sessionId"], NATIVE);
            assert_eq!(
                *sink.prompt_starts.lock(),
                vec![Some("restored-first-prompt".to_owned())]
            );
            assert!(request["params"].get("traceparent").is_none());
            assert!(request["params"].get("trace").is_none());
            assert_eq!(
                sink.hub.persisted_config_options(SESSION),
                Some(fixture_options("saved-model", "high"))
            );
            send_json(
                &mut write,
                json!({"jsonrpc":"2.0", "id":request["id"], "result":{"stopReason":"end_turn"}}),
            )
            .await;
            assert!(completed.await.unwrap().is_ok());
        }
        drop(command_tx);
        // Closing the command loop must not release a cancelled/rejected turn.
        assert!(lines.next_line().await.unwrap().is_none());
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
            .await
            .unwrap();
    assert!(result.is_ok(), "{result:?}");
    let observation = Observation {
        result: Ok(()),
        state,
        sink,
        requests: vec![],
    };
    observation.assert_retained_identity();
    assert_eq!(&observation.texts()[..2], ["saved user", "saved answer"]);
    assert_eq!(
        observation.sink.prompt_starts.lock().len(),
        usize::from(!reject && !cancel)
    );
    assert_eq!(
        *observation.sink.prompt_completions.lock(),
        vec![(
            Some("restored-first-prompt".to_owned()),
            if cancel {
                "Cancelled"
            } else if reject {
                "Error"
            } else {
                "EndTurn"
            }
            .to_owned()
        )]
    );
}

#[tokio::test]
async fn resumed_prompt_waits_for_authoritative_config_replies() {
    exercise_configured_resume(false, false).await;
}

#[tokio::test]
async fn rejected_restore_blocks_the_queued_prompt() {
    exercise_configured_resume(true, false).await;
}

#[tokio::test]
async fn cancel_stays_responsive_while_configuration_is_pending() {
    exercise_configured_resume(false, true).await;
}

#[tokio::test]
async fn resume_uses_native_identity_without_load_or_new() {
    let observed = exercise(true, resume_and_load(), false).await;
    assert!(observed.result.is_ok(), "{:?}", observed.result);
    assert_eq!(observed.methods(), ["initialize", "session/resume"]);
    observed.assert_retained_identity();
    assert_eq!(
        observed.texts(),
        ["saved user", "saved answer", "after resume"]
    );
    assert_eq!(observed.sink.hub.status(SESSION), Some(Status::Running));
}

#[tokio::test]
async fn load_drops_replayed_history_but_keeps_new_notifications() {
    let observed = exercise(true, json!({"loadSession": true}), false).await;
    assert!(observed.result.is_ok(), "{:?}", observed.result);
    assert_eq!(observed.methods(), ["initialize", "session/load"]);
    observed.assert_retained_identity();
    assert_eq!(
        observed.texts(),
        ["saved user", "saved answer", "after resume"]
    );
}

#[tokio::test]
async fn rejected_resume_never_tries_load_or_creates_a_blank_session() {
    let observed = exercise(true, resume_and_load(), true).await;
    assert!(observed.result.is_err());
    assert_eq!(observed.methods(), ["initialize", "session/resume"]);
    observed.assert_retained_identity();
    assert_eq!(observed.texts(), ["saved user", "saved answer"]);
    assert_ne!(observed.sink.hub.status(SESSION), Some(Status::Running));
}

/// codex-acp answers ACP authRequired when the app-server needs a login and
/// no default auth request applies (an expired `ChatGPT` login). The
/// resume keeps the native thread and reports Cowboy's typed "reconnect the
/// same account" state, which the Controller marks as expired authorization
/// and the Machine refuses to retry on an older worker generation.
#[tokio::test]
async fn auth_required_resume_reports_reconnect_and_keeps_the_native_thread() {
    let observed = exercise_rejected(
        NativeStart::Resume(NATIVE.to_owned()),
        resume_and_load(),
        Some(json!({"code": -32000, "message": "Authentication required"})),
    )
    .await;
    let detail = observed.result.as_ref().unwrap_err();
    assert!(
        crate::provider_behavior::is_provider_auth_required_error(detail),
        "{detail}"
    );
    assert!(detail.contains("Reconnect the same"), "{detail}");
    assert_eq!(observed.methods(), ["initialize", "session/resume"]);
    observed.assert_retained_identity();
    assert_eq!(observed.texts(), ["saved user", "saved answer"]);
    assert_ne!(observed.sink.hub.status(SESSION), Some(Status::Running));
}

/// The pre-fix failure: an unconditional API-key default turned the same
/// expired login into an internal error, which is not an authorization state.
#[tokio::test]
async fn internal_api_key_error_at_resume_is_not_an_auth_state() {
    let observed = exercise_rejected(
        NativeStart::Resume(NATIVE.to_owned()),
        resume_and_load(),
        Some(json!({
            "code": -32603,
            "message": "Internal error",
            "data": "CODEX_API_KEY or OPENAI_API_KEY is not set"
        })),
    )
    .await;
    let detail = observed.result.as_ref().unwrap_err();
    assert!(
        !crate::provider_behavior::is_provider_auth_required_error(detail),
        "{detail}"
    );
    observed.assert_retained_identity();
}

#[tokio::test]
async fn rejected_load_preserves_history_and_restores_notification_handling() {
    let observed = exercise(true, json!({"loadSession": true}), true).await;
    assert!(observed.result.is_err());
    assert_eq!(observed.methods(), ["initialize", "session/load"]);
    observed.assert_retained_identity();
    assert_eq!(observed.texts(), ["saved user", "saved answer"]);
    assert_ne!(observed.sink.hub.status(SESSION), Some(Status::Running));
}

#[tokio::test]
async fn unsupported_native_resume_fails_before_session_creation() {
    let observed = exercise(true, json!({}), false).await;
    assert!(observed.result.is_err());
    assert_eq!(observed.methods(), ["initialize"]);
    observed.assert_retained_identity();
    assert_eq!(observed.texts(), ["saved user", "saved answer"]);
}

#[tokio::test]
async fn genuinely_new_sessions_can_still_allocate_native_identity() {
    let observed = exercise(false, json!({}), false).await;
    assert!(observed.result.is_ok(), "{:?}", observed.result);
    assert_eq!(observed.methods(), ["initialize", "session/new"]);
    assert_eq!(observed.sink.allocations.load(Ordering::SeqCst), 1);
    assert_eq!(
        observed
            .sink
            .hub
            .session_info(SESSION)
            .unwrap()
            .meta
            .agent_session_id
            .as_deref(),
        Some("new-native-thread")
    );
}

fn native_activity(state: &str) -> ClaudeSdkMessageNotification {
    ClaudeSdkMessageNotification {
        session_id: NATIVE.to_owned(),
        message: json!({
            "type": "system", "subtype": "session_state_changed",
            "session_id": NATIVE, "state": state,
        }),
    }
}

fn activity_fixture(provider: &str) -> (Arc<ClientState>, Arc<HubSink>) {
    let (mut state, sink) = fixture_state(false);
    Arc::get_mut(&mut state).unwrap().provider_id = provider.to_owned();
    state.activity.lock().native_session_id = Some(NATIVE.to_owned());
    state.set_status(Status::Running, None);
    (state, sink)
}

fn observed_status(sink: &HubSink) -> Status {
    sink.hub.session_info(SESSION).unwrap().meta.status
}

#[test]
fn native_idle_never_finishes_a_pending_prompt_or_clears_a_failure() {
    let (state, sink) = activity_fixture("claude-code");
    state.set_status(Status::Busy, None);
    handle_native_activity(&state, &native_activity("running"));
    handle_native_activity(&state, &native_activity("idle"));
    assert_eq!(observed_status(&sink), Status::Busy);
    state.set_status(Status::Running, None);
    assert_eq!(observed_status(&sink), Status::Running);

    for status in [Status::Starting, Status::Crashed, Status::Exited] {
        state.set_status(status, None);
        handle_native_activity(&state, &native_activity("running"));
        handle_native_activity(&state, &native_activity("idle"));
        assert_eq!(observed_status(&sink), status);
    }
    // Recoverable prompt errors retain their detail on an otherwise live worker.
    state.set_status(Status::Running, Some("recoverable turn failure".to_owned()));
    let before = sink.hub.snapshot(SESSION).unwrap().0.len();
    handle_native_activity(&state, &native_activity("running"));
    handle_native_activity(&state, &native_activity("idle"));
    assert_eq!(sink.hub.snapshot(SESSION).unwrap().0.len(), before);
}

#[test]
fn native_activity_ignores_history_other_sessions_and_unrelated_messages() {
    let (state, sink) = activity_fixture("claude-deepseek");
    state.suppress_updates.store(true, Ordering::SeqCst);
    handle_native_activity(&state, &native_activity("running"));
    assert_eq!(observed_status(&sink), Status::Running);
    state.suppress_updates.store(false, Ordering::SeqCst);

    let mut wrong_session = native_activity("running");
    wrong_session.session_id = "other".to_owned();
    handle_native_activity(&state, &wrong_session);
    wrong_session.message["session_id"] = "other".into();
    handle_native_activity(&state, &wrong_session);
    let mut unrelated = native_activity("running");
    unrelated.message["subtype"] = "task_started".into();
    handle_native_activity(&state, &unrelated);
    handle_native_activity(&state, &native_activity("future-state"));
    assert_eq!(observed_status(&sink), Status::Running);

    handle_native_activity(&state, &native_activity("requires_action"));
    assert_eq!(observed_status(&sink), Status::Busy);
    handle_native_activity(&state, &native_activity("idle"));
    assert_eq!(observed_status(&sink), Status::Running);

    let (other, other_sink) = activity_fixture("codex");
    handle_native_activity(&other, &native_activity("running"));
    assert_eq!(observed_status(&other_sink), Status::Running);
}

fn native_api_error(retry_in_ms: u64) -> ClaudeSdkMessageNotification {
    ClaudeSdkMessageNotification {
        session_id: NATIVE.to_owned(),
        message: json!({
            "type": "system", "subtype": "api_error", "session_id": NATIVE,
            "error": {
                "status": 429,
                "rateLimits": {
                    "rateLimitType": "seven_day_overage_included",
                    "resetsAt": 1_789_884_000_i64
                }
            },
            "retryInMs": retry_in_ms, "retryAttempt": 1, "maxRetries": 300,
        }),
    }
}

/// A rate limit is the provider explaining its own silence, and the SDK states
/// it once and then says nothing for the whole wait. Cowboy has to hold that
/// explanation for exactly as long as it is true: from the frame that states it
/// until the turn proves the request finally landed.
#[test]
fn a_rate_limited_turn_holds_the_provider_reason_until_progress_resumes() {
    let (state, _sink) = activity_fixture("claude-code");
    *state.model_label.lock() = Some("Fable 5.1".to_owned());

    handle_native_activity(&state, &native_api_error(3_469_283));
    let reason = match backoff_verdict(state.backoff.lock().as_ref(), Instant::now()) {
        BackoffVerdict::Hopeless(reason) => reason,
        other => panic!("an hour-long wait must not read as a wedge or a short one: {other:?}"),
    };
    assert!(reason.contains("Fable 5.1"), "{reason}");
    assert!(reason.contains("seven_day_overage_included"), "{reason}");

    // Another native session's limit is not this turn's silence.
    state.backoff.lock().take();
    let mut elsewhere = native_api_error(3_469_283);
    elsewhere.message["session_id"] = "other".into();
    handle_native_activity(&state, &elsewhere);
    assert!(state.backoff.lock().is_none());

    // Streamed progress proves the request landed, so the wait is spent — a
    // stale reason would otherwise end the next quiet stretch as a rate limit.
    handle_native_activity(&state, &native_api_error(3_469_283));
    note_turn_progress(
        &state,
        &json!({"sessionUpdate": "agent_message_chunk", "content": {"type": "text", "text": "hi"}}),
    );
    assert!(state.backoff.lock().is_none());
}

fn native_background_tasks(tasks: &Value) -> ClaudeSdkMessageNotification {
    ClaudeSdkMessageNotification {
        session_id: NATIVE.to_owned(),
        message: json!({
            "type": "system", "subtype": "background_tasks_changed",
            "session_id": NATIVE, "tasks": tasks,
        }),
    }
}

fn observed_background_tasks(sink: &HubSink) -> u32 {
    sink.hub
        .session_info(SESSION)
        .unwrap()
        .meta
        .background_tasks
}

async fn session_info_background_counts(provider: &str, updates: &[(&str, Value)]) -> Vec<u32> {
    let (state, sink) = activity_fixture(provider);
    let (client_io, mut peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (observed_tx, mut observed_rx) = mpsc::unbounded_channel();
    let (done_tx, done_rx) = oneshot::channel();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&state, &notification);
                assert_eq!(observed_status(&sink), Status::Running);
                observed_tx.send(observed_background_tasks(&sink)).unwrap();
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |_: ConnectionTo<Agent>| {
                done_rx.await.unwrap();
                Ok(())
            },
        );
    let peer = async {
        let mut counts = Vec::new();
        for (native_session, meta) in updates {
            send_json(
                &mut peer_io,
                json!({"jsonrpc": "2.0", "method": "session/update", "params": {
                    "sessionId": native_session,
                    "update": {"sessionUpdate": "session_info_update", "_meta": meta},
                }}),
            )
            .await;
            counts.push(observed_rx.recv().await.unwrap());
        }
        done_tx.send(()).unwrap();
        counts
    };
    let (result, counts) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
            .await
            .expect("bounded ACP session info fixture");
    result.unwrap();
    counts
}

#[tokio::test]
async fn session_info_ignores_unknown_metadata_over_acp() {
    let counts =
        session_info_background_counts("codex", &[(NATIVE, json!({"futureKey": [1, 2]}))]).await;
    assert_eq!(counts, [0]);
}

#[tokio::test]
async fn codex_session_info_reports_background_work_over_acp() {
    for provider in ["codex", "codex-custom"] {
        let counts = session_info_background_counts(
            provider,
            &[
                (NATIVE, json!({"cowboyBackgroundTasks": {"count": 2}})),
                (NATIVE, json!({"cowboyBackgroundTasks": {"count": 0}})),
                (NATIVE, json!({"cowboyBackgroundTasks": {"count": 2}})),
                (
                    "other-thread",
                    json!({"cowboyBackgroundTasks": {"count": 0}}),
                ),
                (NATIVE, json!({"cowboyBackgroundTasks": {"count": -1}})),
                (
                    NATIVE,
                    json!({"cowboyBackgroundTasks": {"count": u64::MAX}}),
                ),
                (NATIVE, json!({"cowboyBackgroundTasks": {"count": 0}})),
            ],
        )
        .await;
        assert_eq!(counts, [2, 0, 2, 2, 2, u32::MAX, 0]);
    }
}

#[tokio::test]
async fn non_codex_session_info_cannot_report_codex_background_work() {
    let counts = session_info_background_counts(
        "claude-code",
        &[(NATIVE, json!({"cowboyBackgroundTasks": {"count": 2}}))],
    )
    .await;
    assert_eq!(counts, [0]);
}

#[test]
fn native_background_tasks_project_activity_without_holding_the_prompt() {
    let (state, sink) = activity_fixture("claude-code");
    // The prompt returned while a Monitor and a backgrounded shell still run.
    handle_native_activity(
        &state,
        &native_background_tasks(&json!([
            {"task_id": "m1", "task_type": "local_bash", "description": "watch gate"},
            {"task_id": "b1", "task_type": "local_bash", "description": "build"},
            {"task_id": "d1", "task_type": "dream", "description": "memory", "ambient": true},
        ])),
    );
    assert_eq!(observed_background_tasks(&sink), 2);
    // Presentation only: the idle prompt remains dispatchable.
    assert_eq!(observed_status(&sink), Status::Running);
    let before = sink.hub.snapshot(SESSION).unwrap().0.len();

    // Another session's level, history replay, and malformed payloads are ignored.
    let mut other = native_background_tasks(&json!([]));
    other.session_id = "other".to_owned();
    other.message["session_id"] = "other".into();
    handle_native_activity(&state, &other);
    state.suppress_updates.store(true, Ordering::SeqCst);
    handle_native_activity(&state, &native_background_tasks(&json!([])));
    state.suppress_updates.store(false, Ordering::SeqCst);
    handle_native_activity(&state, &native_background_tasks(&json!(null)));
    assert_eq!(observed_background_tasks(&sink), 2);

    // REPLACE semantics: the level, not paired edges, drives the count.
    handle_native_activity(
        &state,
        &native_background_tasks(&json!([
            {"task_id": "m1", "task_type": "local_bash", "description": "watch gate"},
        ])),
    );
    assert_eq!(observed_background_tasks(&sink), 1);
    handle_native_activity(&state, &native_background_tasks(&json!([])));
    assert_eq!(observed_background_tasks(&sink), 0);
    // The level is session metadata, never a transcript row.
    assert_eq!(sink.hub.snapshot(SESSION).unwrap().0.len(), before);

    let (other_provider, other_sink) = activity_fixture("codex");
    handle_native_activity(
        &other_provider,
        &native_background_tasks(&json!([{"task_id": "x", "task_type": "local_bash"}])),
    );
    assert_eq!(observed_background_tasks(&other_sink), 0);
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Keep the complete prompt/native lifecycle in wire order.
async fn native_background_resume_restores_busy_after_prompt_response_over_acp() {
    let (state, sink) = activity_fixture("claude-code");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let (observed_tx, mut observed_rx) = watch::channel(0_usize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: ClaudeSdkMessageNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_native_activity(&notifications, &notification);
                observed_tx.send_modify(|count| *count += 1);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "claude-code",
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(initialize["method"], "initialize");
        send_json(
            &mut writer,
            json!({
                "jsonrpc": "2.0", "id": initialize["id"],
                "result": {"protocolVersion": 1, "agentCapabilities": {}}
            }),
        )
        .await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(new["method"], "session/new");
        assert_eq!(
            new["params"]["_meta"]["claudeCode"]["emitRawSDKMessages"],
            json!([
                {"type": "system", "subtype": "session_state_changed"},
                {"type": "system", "subtype": "background_tasks_changed"},
                {"type": "system", "subtype": "api_error"}
            ])
        );
        send_json(
            &mut writer,
            json!({
                "jsonrpc": "2.0", "id": new["id"], "result": {"sessionId": NATIVE}
            }),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        command_tx
            .send(AgentCommand::Prompt(
                vec![ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("build"),
                )],
                None,
                None,
            ))
            .unwrap();
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        send_json(&mut writer, json!({
            "jsonrpc": "2.0", "method": "_claude/sdkMessage", "params": native_activity("running")
        })).await;
        observed_rx.wait_for(|count| *count == 1).await.unwrap();
        send_json(
            &mut writer,
            json!({
                "jsonrpc": "2.0", "id": prompt["id"], "result": {"stopReason": "end_turn"}
            }),
        )
        .await;
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(state.activity.lock().prompt_status, Status::Running);
        assert_eq!(observed_status(&sink), Status::Busy);
        // The original prompt ends, then a shell completion wakes the SDK with
        // no new session/prompt request. Repeated native edges are idempotent.
        for (count, native, expected) in [
            (2, "idle", Status::Running),
            (3, "running", Status::Busy),
            (4, "running", Status::Busy),
            (5, "requires_action", Status::Busy),
            (6, "idle", Status::Running),
        ] {
            send_json(&mut writer, json!({
                "jsonrpc": "2.0", "method": "_claude/sdkMessage", "params": native_activity(native)
            })).await;
            observed_rx
                .wait_for(|observed| *observed == count)
                .await
                .unwrap();
            assert_eq!(observed_status(&sink), expected);
        }
        assert_eq!(sink.prompt_starts.lock().len(), 1);
        assert_eq!(sink.prompt_completions.lock().len(), 1);
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.event, Event::TurnEnd { .. }))
                .count(),
            1
        );
        assert!(events.iter().all(|event| {
            !serde_json::to_string(event)
                .unwrap()
                .contains("session_state_changed")
        }));
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded native activity fixture");
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // Exercise the complete concurrent native wire lifecycle.
async fn current_turn_injects_without_cancel_or_new_prompt_and_refuses_idle() {
    let (state, sink) = activity_fixture("claude-code");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "claude-code",
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(&mut writer, json!({"jsonrpc":"2.0","id":initialize["id"],"result":{
            "protocolVersion":1,"agentCapabilities":{},"_meta":{"steering":{"supported":true,"idleBehavior":"promptRequired","priorities":["now","next"]}}
        }})).await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let blocks = || {
            vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new("correction"),
            )]
        };
        command_tx
            .send(AgentCommand::Prompt(blocks(), Some("first".into()), None))
            .unwrap();
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        command_tx
            .send(AgentCommand::Steer {
                blocks: blocks(),
                cmid: "steered".into(),
                next_checkpoint: false,
                target: None,
            })
            .unwrap();
        let steer: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(steer["method"], "_session/steering");
        assert_eq!(
            steer["params"]["_meta"]["steering"]["idleBehavior"],
            "promptRequired"
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":steer["id"],"result":{"outcome":"injected"}}),
        )
        .await;
        loop {
            let events = sink.hub.snapshot(SESSION).unwrap().0;
            if events.iter().any(|entry| matches!(&entry.event, Event::Update { update } if update["cmid"] == "steered" && update["outcome"] == "injected")) { break; }
            tokio::task::yield_now().await;
        }
        // The steer is its own delivery, not a tail of the opening prompt.
        assert_eq!(state.last_echoed_user_contents.lock().len(), 2);
        assert_eq!(sink.prompt_starts.lock().len(), 1);
        assert!(sink.prompt_completions.lock().is_empty());
        command_tx
            .send(AgentCommand::Steer {
                blocks: blocks(),
                cmid: "checkpoint".into(),
                next_checkpoint: true,
                target: None,
            })
            .unwrap();
        let checkpoint: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(checkpoint["method"], "_session/steering");
        assert_eq!(
            checkpoint["params"]["_meta"]["steering"]["priority"],
            "next"
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":checkpoint["id"],"result":{"outcome":"injected"}}),
        )
        .await;
        command_tx
            .send(AgentCommand::CancelTurn {
                target: crate::send_delivery::DeliveryTarget {
                    worker_epoch: "stale-worker".into(),
                    turn_id: "stale-turn".into(),
                },
                cmid: "stale-cancel".into(),
            })
            .unwrap();
        loop {
            let events = sink.hub.snapshot(SESSION).unwrap().0;
            if events.iter().any(|entry| matches!(&entry.event, Event::Update { update } if update["cmid"] == "stale-cancel" && update["outcome"] == "not_delivered")) { break; }
            tokio::task::yield_now().await;
        }
        assert!(
            tokio::time::timeout(Duration::from_millis(20), lines.next_line())
                .await
                .is_err()
        );
        command_tx
            .send(AgentCommand::CancelTurn {
                target: crate::send_delivery::DeliveryTarget {
                    worker_epoch: "fixture-worker".into(),
                    turn_id: "fixture-turn".into(),
                },
                cmid: "matching-cancel".into(),
            })
            .unwrap();
        let cancellation: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(cancellation["method"], "session/cancel");
        assert_eq!(cancellation["params"]["sessionId"], NATIVE);
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}),
        )
        .await;
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        command_tx
            .send(AgentCommand::Steer {
                blocks: blocks(),
                cmid: "idle".into(),
                next_checkpoint: false,
                target: None,
            })
            .unwrap();
        loop {
            let events = sink.hub.snapshot(SESSION).unwrap().0;
            if events.iter().any(|entry| matches!(&entry.event, Event::Update { update } if update["cmid"] == "idle" && update["outcome"] == "not_delivered")) { break; }
            tokio::task::yield_now().await;
        }
        // The prompt watchdog may repeat the same cancellation when its watch
        // wakes. Idle steering must never emit another prompt or steering RPC.
        while let Ok(line) =
            tokio::time::timeout(Duration::from_millis(20), lines.next_line()).await
        {
            let frame: Value = serde_json::from_str(&line.unwrap().unwrap()).unwrap();
            assert_eq!(frame["method"], "session/cancel");
            assert_eq!(frame["params"]["sessionId"], NATIVE);
        }
        assert_eq!(sink.prompt_starts.lock().len(), 1);
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded steering fixture");
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // The two prompts must share one real ACP connection.
async fn partial_stream_failure_keeps_native_session_without_replaying_completed_work() {
    let (state, sink) = activity_fixture("claude-code");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notifications, &notification);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "claude-code",
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        for (method, result) in [
            (
                "initialize",
                json!({"protocolVersion": 1, "agentCapabilities": {}}),
            ),
            ("session/new", json!({"sessionId": NATIVE})),
        ] {
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            assert_eq!(request["method"], method);
            send_json(
                &mut writer,
                json!({"jsonrpc":"2.0", "id":request["id"], "result":result}),
            )
            .await;
        }
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let message =
            "API Error: Connection lost mid-response. The response above may be incomplete.";
        for (index, text) in ["write the file", "continue from the saved result"]
            .iter()
            .enumerate()
        {
            let (complete, completed) = oneshot::channel();
            command_tx
                .send(AgentCommand::Prompt(
                    vec![ContentBlock::Text(
                        agent_client_protocol::v1::schema::TextContent::new(*text),
                    )],
                    Some(format!("stream-prompt-{index}")),
                    Some(complete),
                ))
                .unwrap();
            let request: Value =
                serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
            // Any automatic replay or native-session reconstruction fails here.
            assert_eq!(request["method"], "session/prompt");
            assert_eq!(request["params"]["sessionId"], NATIVE);
            assert_eq!(request["params"]["prompt"][0]["text"], *text);
            if index == 0 {
                for update in [
                    json!({"sessionUpdate":"tool_call", "toolCallId":"write-once", "title":"Write file", "kind":"edit", "status":"completed"}),
                    json!({"sessionUpdate":"tool_call", "toolCallId":"incomplete", "title":"Terminal", "kind":"execute"}),
                ] {
                    send_json(&mut writer, json!({"jsonrpc":"2.0", "method":"session/update", "params":{"sessionId":NATIVE, "update":update}})).await;
                }
                send_json(
                    &mut writer,
                    notification(NATIVE, "agent_message_chunk", message),
                )
                .await;
                send_json(
                    &mut writer,
                    json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                        "code":-32603, "message":message, "data":{"errorKind":"server_error"}
                    }}),
                )
                .await;
                assert!(completed.await.unwrap().unwrap_err().contains(message));
            } else {
                send_json(
                    &mut writer,
                    notification(
                        NATIVE,
                        "agent_message_chunk",
                        "Continued after the saved tool result.",
                    ),
                )
                .await;
                send_json(&mut writer, json!({"jsonrpc":"2.0", "id":request["id"], "result":{"stopReason":"end_turn"}})).await;
                assert_eq!(
                    completed.await.unwrap().unwrap(),
                    "Continued after the saved tool result."
                );
            }
            while observed_status(&sink) == Status::Busy {
                tokio::task::yield_now().await;
            }
            assert_eq!(observed_status(&sink), Status::Running);
            assert_eq!(
                sink.hub
                    .session_info(SESSION)
                    .unwrap()
                    .meta
                    .agent_session_id
                    .as_deref(),
                Some(NATIVE)
            );
        }
        assert_eq!(sink.allocations.load(Ordering::SeqCst), 1);
        assert_eq!(sink.prompt_starts.lock().len(), 2);
        assert_eq!(sink.prompt_completions.lock().len(), 2);
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        let completed_tools = events.iter().filter(|event| matches!(&event.event,
            Event::Update { update } if update["toolCallId"] == "write-once" && update["status"] == "completed"
        )).count();
        assert_eq!(completed_tools, 1);
        let failures = events.iter().filter(|event| matches!(&event.event, Event::TurnEnd { stop_reason, .. } if stop_reason.starts_with("error:"))).count();
        assert_eq!(failures, 1);
        assert!(!events.iter().any(|event| matches!(
            event.event,
            Event::Lifecycle {
                status: Status::Crashed,
                ..
            }
        )));
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded partial-stream recovery fixture");
}

#[test]
fn incomplete_tool_bookkeeping_fails_the_turn_but_keeps_the_worker() {
    // The exact detail of a session that had just ended its turn normally: the
    // tool had a result in the native transcript, 48 minutes before this error.
    let detail = "Internal error: Claude ended the turn without returning results for tool calls: toolu_01SwPmTTqAo1NZ1zh8jFDY88: {\n  \"errorKind\": \"incomplete_tool_call\"\n}";
    for manifest in [
        include_str!("../plugins/claude-code/provider.json"),
        include_str!("../plugins/claude-deepseek/provider.json"),
    ] {
        let source: cowboy_provider_sdk::StandardProviderSource =
            serde_json::from_str(manifest).unwrap();
        let behavior = source.compile().unwrap().runtime.behavior;
        assert!(crate::provider::keeps_worker_alive_for_behavior(
            &behavior, detail
        ));
        // The tool may have run; never replay the prompt.
        assert!(!crate::provider::should_retry_without_visible_update(
            &behavior, detail, false, 0
        ));
    }
}

#[test]
fn partial_stream_policy_preserves_worker_but_never_replays_a_prompt() {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!("../plugins/claude-code/provider.json")).unwrap();
    let behavior = source.compile().unwrap().runtime.behavior;
    for reason in [
        "Connection lost mid-response",
        "Server error mid-response",
        "The response stopped arriving",
        "Your computer went to sleep mid-response",
    ] {
        let detail = format!(
            "Internal error: API Error: {reason}. The response above may be incomplete.: {{\"errorKind\":\"server_error\"}}"
        );
        assert!(crate::provider::keeps_worker_alive_for_behavior(
            &behavior, &detail
        ));
        for visible in [false, true] {
            assert!(!crate::provider::should_retry_without_visible_update(
                &behavior, &detail, visible, 0
            ));
        }
    }
    for detail in [
        "Internal error: API Error: authentication failed",
        "Internal error: API Error: permission denied",
        "Internal error: connection closed",
        "API Error: Connection lost mid-response.",
        "The response above may be incomplete.",
    ] {
        assert!(!crate::provider::keeps_worker_alive_for_behavior(
            &behavior, detail
        ));
    }
}

#[test]
fn codex_overloaded_model_fails_the_turn_but_keeps_the_worker() {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!("../plugins/codex/provider.json")).unwrap();
    let behavior = source.compile().unwrap().runtime.behavior;
    // The exact detail the patched codex-acp produced on 2026-11-02/03; each
    // one used to mark the session crashed and cost a worker restart.
    let overloaded = "Internal error: {\n  \"message\": \"Selected model is at capacity. Please try a different model.\",\n  \"codexErrorInfo\": \"serverOverloaded\"\n}";
    assert!(crate::provider::keeps_worker_alive_for_behavior(
        &behavior, overloaded
    ));
    // Tools may already have run before the capacity error; never replay.
    assert!(!crate::provider::should_retry_without_visible_update(
        &behavior, overloaded, false, 0
    ));
    for detail in [
        "Internal error: CODEX_API_KEY or OPENAI_API_KEY is not set",
        "Internal error: connection closed",
    ] {
        assert!(!crate::provider::keeps_worker_alive_for_behavior(
            &behavior, detail
        ));
    }
}

#[test]
fn antigravity_step_failure_keeps_worker_alive_and_never_replays_a_prompt() {
    let source: cowboy_provider_sdk::StandardProviderSource =
        serde_json::from_str(include_str!("../plugins/antigravity/provider.json")).unwrap();
    let behavior = source.compile().unwrap().runtime.behavior;
    for detail in [
        "antigravity_step_failed:not_found_404: {\n  \"message\": \"Antigravity backend error (NOT_FOUND, HTTP 404).\",\n  \"errorKind\": \"provider_step_failed\",\n  \"cowboy\": {\"antigravity_backend\": {\"class\": \"ok\"}, \"antigravity_step_failure\": {\"status\": \"NOT_FOUND\", \"code\": 404}}\n}",
        "antigravity_step_failed:invalid_argument_400: {\n  \"message\": \"Antigravity backend error (INVALID_ARGUMENT, HTTP 400).\",\n  \"errorKind\": \"provider_step_failed\",\n  \"cowboy\": {\"antigravity_backend\": {\"class\": \"ok\"}, \"antigravity_step_failure\": {\"status\": \"INVALID_ARGUMENT\", \"code\": 400}}\n}",
    ] {
        assert!(crate::provider::keeps_worker_alive_for_behavior(
            &behavior, detail
        ));
        for visible in [false, true] {
            assert!(!crate::provider::should_retry_without_visible_update(
                &behavior, detail, visible, 0
            ));
        }
    }
    // Unstructured mention without the structured errorKind does not keep a dead worker alive.
    assert!(!crate::provider::keeps_worker_alive_for_behavior(
        &behavior,
        "antigravity_step_failed:not_found_404"
    ));
}

fn native_cycle(cycle: Option<&str>) -> ClaudeSdkMessageNotification {
    ClaudeSdkMessageNotification {
        session_id: NATIVE.to_owned(),
        message: json!({
            "type": "system", "subtype": "cowboy_native_cycle",
            "session_id": NATIVE, "cycle_id": cycle,
        }),
    }
}

/// Claude's self-started follow-up has no prompt. A steer addressed to the
/// adapter's exact cycle name reaches the adapter with that name; any other
/// cycle, or one that ended, is refused here without a native request.
#[tokio::test]
#[allow(clippy::too_many_lines)] // One real ACP connection across the cycle's lifetime.
async fn a_self_started_cycle_is_steerable_only_by_its_exact_name() {
    let (state, sink) = activity_fixture("claude-code");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "claude-code",
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(&mut writer, json!({"jsonrpc":"2.0","id":initialize["id"],"result":{
            "protocolVersion":1,"agentCapabilities":{},"_meta":{"steering":{"supported":true,"idleBehavior":"promptRequired","priorities":["now","next"]}}
        }})).await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        sink.hub.set_status(SESSION, Status::Busy, None);
        // The production connection routes `_claude/sdkMessage` here.
        handle_native_activity(&state, &native_cycle(Some("native-a")));
        assert_eq!(
            *sink.native_cycles.lock(),
            vec![Some("native-a".to_owned())]
        );
        handle_native_activity(&state, &native_cycle(Some("native-a")));
        assert_eq!(
            sink.native_cycles.lock().len(),
            1,
            "an unchanged name is not re-announced"
        );
        let blocks = || {
            vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new("correction"),
            )]
        };
        let steer = |cmid: &str, cycle: &str, next_checkpoint: bool| AgentCommand::Steer {
            blocks: blocks(),
            cmid: cmid.into(),
            next_checkpoint,
            target: Some(crate::send_delivery::DeliveryTarget {
                worker_epoch: "fixture-worker".into(),
                turn_id: cycle.into(),
            }),
        };
        let outcome = |cmid: &'static str, expected: &'static str| {
            let hub = sink.hub.clone();
            async move {
                loop {
                    let events = hub.snapshot(SESSION).unwrap().0;
                    if events.iter().any(|entry| matches!(&entry.event, Event::Update { update } if update["cmid"] == cmid && update["outcome"] == expected)) { break; }
                    tokio::task::yield_now().await;
                }
            }
        };
        command_tx.send(steer("join", "native-a", true)).unwrap();
        let request: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(request["method"], "_session/steering");
        assert_eq!(
            request["params"]["_meta"]["steering"]["nativeCycle"],
            "native-a"
        );
        assert_eq!(request["params"]["_meta"]["steering"]["priority"], "next");
        assert_eq!(
            request["params"]["_meta"]["steering"]["idleBehavior"],
            "promptRequired"
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":request["id"],"result":{"outcome":"injected"}}),
        )
        .await;
        outcome("join", "injected").await;
        assert!(
            sink.hub
                .snapshot(SESSION)
                .unwrap()
                .0
                .iter()
                .any(|entry| matches!(
                    &entry.event,
                    Event::Update { update } if update["sessionUpdate"] == "user_message_chunk"
                        && update["_meta"]["cowboyDelivery"] == "current_turn"
                )),
            "the joined message is echoed once as current-turn delivery"
        );

        // A different (earlier or later) cycle is never joined.
        command_tx.send(steer("other", "native-b", false)).unwrap();
        outcome("other", "not_delivered").await;
        // The cycle ended: its name no longer addresses anything.
        handle_native_activity(&state, &native_cycle(None));
        assert_eq!(sink.native_cycles.lock().last(), Some(&None));
        assert_eq!(*state.native_cycle.lock(), None);
        command_tx.send(steer("ended", "native-a", false)).unwrap();
        outcome("ended", "not_delivered").await;
        assert!(
            tokio::time::timeout(Duration::from_millis(20), lines.next_line())
                .await
                .is_err(),
            "a refused cycle steer sends no native request"
        );
        assert!(
            sink.prompt_starts.lock().is_empty(),
            "joining never sends session/prompt"
        );
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded native-cycle fixture");
}

const CHILD: &str = "child-session";

fn update_of(session: &str, update: Value) -> Value {
    let mut notification = json!({"jsonrpc": "2.0", "method": "session/update", "params": {
        "sessionId": session
    }});
    notification["params"]["update"] = update;
    notification
}

fn timeline_updates(sink: &HubSink) -> Vec<Value> {
    sink.hub
        .snapshot(SESSION)
        .unwrap()
        .0
        .into_iter()
        .filter_map(|entry| match entry.event {
            Event::Update { update } => Some(update),
            _ => None,
        })
        .collect()
}

fn subagent_row(sink: &HubSink, child: &str) -> Option<Value> {
    timeline_updates(sink).into_iter().rev().find(|update| {
        update["sessionUpdate"] == subagents::SUBAGENT_UPDATE && update["sessionId"] == child
    })
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // One subagent's complete wire lifecycle, in order.
async fn a_child_session_is_one_live_row_and_stops_alone() {
    let (state, sink) = activity_fixture("fixture-provider");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let (observed_tx, mut observed_rx) = watch::channel(0_usize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notification: SessionNotification,
                        _: ConnectionTo<Agent>|
                        -> Result<(), Error> {
                handle_session_notification(&notifications, &notification);
                observed_tx.send_modify(|count| *count += 1);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "fixture-provider",
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let mut next = async || -> Value {
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };
        let initialize = next().await;
        assert_eq!(initialize["method"], "initialize");
        assert_eq!(
            initialize["params"]["clientCapabilities"]["subagents"],
            json!({})
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":initialize["id"],"result":{
                "protocolVersion":1,"agentCapabilities":{}
            }}),
        )
        .await;
        let new = next().await;
        assert_eq!(new["method"], "session/new");
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        command_tx
            .send(AgentCommand::Prompt(
                vec![ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("delegate"),
                )],
                None,
                None,
            ))
            .unwrap();
        let prompt = next().await;
        assert_eq!(prompt["method"], "session/prompt");
        let baseline = *observed_rx.borrow();
        // The scripted adapter's RFD form: announce, delegate, then the
        // child's own traffic on its own session id.
        let wire = [
            update_of(
                NATIVE,
                json!({
                    "sessionUpdate": "subagent_update", "sessionId": CHILD,
                    "title": "Explore", "description": "Explore",
                    "capabilities": {"cancel": {}}, "state": {"state": "running"},
                }),
            ),
            update_of(
                NATIVE,
                json!({
                    "sessionUpdate": "session_message", "messageId": "toolu_1",
                    "senderSessionId": NATIVE, "recipientSessionId": CHILD,
                    "recipientMessageId": "toolu_1",
                    "content": [{"type": "text", "text": "Find the flaky test"}],
                }),
            ),
            update_of(
                CHILD,
                json!({
                    "sessionUpdate": "config_option_update",
                    "configOptions": [{"id": "model", "name": "Model", "type": "select",
                        "currentValue": "child-model", "options": [{"value": "child-model", "name": "Child"}]}],
                }),
            ),
            update_of(
                CHILD,
                json!({
                    "sessionUpdate": "tool_call", "toolCallId": "child-tool",
                    "title": "Read tests.rs", "kind": "read", "status": "in_progress",
                }),
            ),
            update_of(
                CHILD,
                json!({
                    "sessionUpdate": "agent_message_chunk", "messageId": "child-message",
                    "content": {"type": "text", "text": "Looking"},
                }),
            ),
            update_of(
                NATIVE,
                json!({
                    "sessionUpdate": "agent_message_chunk",
                    "content": {"type": "text", "text": "Parent waits."},
                }),
            ),
        ];
        for (index, notification) in wire.into_iter().enumerate() {
            send_json(&mut writer, notification).await;
            observed_rx
                .wait_for(|count| *count > baseline + index)
                .await
                .unwrap();
        }
        let updates = timeline_updates(&sink);
        assert!(
            updates
                .iter()
                .all(|update| update["toolCallId"] != "child-tool"
                    && update["content"]["text"] != "Looking"
                    && update["sessionUpdate"] != "session_message"),
            "child traffic never enters the parent timeline: {updates:?}"
        );
        assert!(
            !sink
                .hub
                .config_options(SESSION)
                .unwrap_or_default()
                .to_string()
                .contains("child-model"),
            "a child's configuration is not the parent's"
        );
        assert_eq!(
            updates
                .iter()
                .filter(|update| update["sessionUpdate"] == subagents::SUBAGENT_UPDATE)
                .count(),
            1,
            "one durable row per child: {updates:?}"
        );
        let row = subagent_row(&sink, CHILD).expect("subagent row");
        assert_eq!(row["title"], "Explore");
        assert_eq!(row["state"], "running");
        assert_eq!(row["cancellable"], true);
        assert_eq!(row["prompt"], "Find the flaky test");
        assert_eq!(row["toolCalls"], 1);
        assert_eq!(row["activity"][0]["title"], "Read tests.rs");
        assert_eq!(row["activity"][1]["text"], "Looking");
        assert!(
            updates
                .iter()
                .any(|update| update["content"]["text"] == "Parent waits.")
        );
        assert_eq!(
            sink.hub
                .session_info(SESSION)
                .unwrap()
                .meta
                .background_tasks,
            1,
            "a working subagent is activity"
        );

        command_tx
            .send(AgentCommand::CancelSubagent {
                subagent_session_id: CHILD.to_owned(),
            })
            .unwrap();
        let cancel = next().await;
        assert_eq!(cancel["method"], "session/cancel");
        assert_eq!(
            cancel["params"]["sessionId"], CHILD,
            "only the child is cancelled"
        );
        let baseline = *observed_rx.borrow();
        for (index, notification) in [
            update_of(
                NATIVE,
                json!({
                    "sessionUpdate": "subagent_update", "sessionId": CHILD,
                    "state": {"state": "idle", "stopReason": "cancelled"},
                }),
            ),
            update_of(
                NATIVE,
                json!({
                    "sessionUpdate": "subagent_update", "sessionId": CHILD,
                    "capabilities": {"cancel": null},
                }),
            ),
        ]
        .into_iter()
        .enumerate()
        {
            send_json(&mut writer, notification).await;
            observed_rx
                .wait_for(|count| *count > baseline + index)
                .await
                .unwrap();
        }
        let row = subagent_row(&sink, CHILD).expect("subagent row");
        assert_eq!(row["state"], "idle");
        assert_eq!(row["stopReason"], "cancelled");
        assert_eq!(row["cancellable"], false);
        assert_eq!(
            sink.hub
                .session_info(SESSION)
                .unwrap()
                .meta
                .background_tasks,
            0
        );
        // A stop for a child that no longer works never reaches the adapter.
        command_tx
            .send(AgentCommand::CancelSubagent {
                subagent_session_id: CHILD.to_owned(),
            })
            .unwrap();
        command_tx
            .send(AgentCommand::CancelSubagent {
                subagent_session_id: NATIVE.to_owned(),
            })
            .unwrap();
        assert!(
            tokio::time::timeout(Duration::from_millis(50), lines.next_line())
                .await
                .is_err(),
            "no session/cancel for an idle or unknown subagent"
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":prompt["id"],"result":{"stopReason":"end_turn"}}),
        )
        .await;
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded subagent fixture");
}

#[test]
fn a_child_request_names_its_subagent_and_a_root_request_does_not() {
    let (state, _sink) = activity_fixture("fixture-provider");
    state.subagents.lock().route(
        NATIVE,
        &json!({"sessionUpdate": "subagent_update", "sessionId": CHILD, "title": "Reviewer"}),
        std::time::Instant::now(),
        1,
    );
    let mut child = json!({"toolCallId": "t", "title": "Run tests"});
    tag_subagent_request(&state, CHILD, &mut child);
    assert_eq!(
        child["_cowboy"]["subagent"],
        json!({"sessionId": CHILD, "title": "Reviewer"})
    );
    let mut elicitation = json!({"title": "Pick", "_cowboy": {"elicitation": {"mode": "form"}}});
    tag_subagent_request(&state, CHILD, &mut elicitation);
    assert_eq!(elicitation["_cowboy"]["elicitation"]["mode"], "form");
    assert_eq!(elicitation["_cowboy"]["subagent"]["title"], "Reviewer");
    let mut root = json!({"toolCallId": "t", "title": "Run tests"});
    tag_subagent_request(&state, NATIVE, &mut root);
    assert!(root.get("_cowboy").is_none());
}

#[test]
fn an_agent_completed_url_elicitation_is_accepted_and_resolved_once() {
    let (state, sink) = fixture_state(false);
    let (tx, mut rx) = oneshot::channel::<Option<String>>();
    state.pending.lock().insert("7".to_owned(), tx);
    state.elicitations.lock().insert("7".to_owned());
    state
        .url_elicitations
        .lock()
        .insert("login-1".to_owned(), "7".to_owned());

    assert!(!complete_url_elicitation(&state, "unknown"));
    assert!(complete_url_elicitation(&state, "login-1"));
    assert_eq!(rx.try_recv().unwrap(), Some(ELICITATION_ACCEPT.to_owned()));
    assert!(state.pending.lock().is_empty());
    assert!(state.elicitations.lock().is_empty());
    assert!(state.url_elicitations.lock().is_empty());
    // A repeated notification, or one after the user answered, is a no-op.
    assert!(!complete_url_elicitation(&state, "login-1"));

    let resolved: Vec<_> = sink
        .hub
        .snapshot(SESSION)
        .unwrap()
        .0
        .into_iter()
        .filter_map(|envelope| match envelope.event {
            Event::PermissionResolved {
                request_id,
                option_id,
            } => Some((request_id, option_id)),
            _ => None,
        })
        .collect();
    assert_eq!(
        resolved,
        vec![("7".to_owned(), Some(ELICITATION_ACCEPT.to_owned()))]
    );
}

#[test]
fn an_answered_url_elicitation_forgets_its_completion_id() {
    let (state, _sink) = fixture_state(false);
    state
        .url_elicitations
        .lock()
        .insert("login-2".to_owned(), "9".to_owned());
    forget_url_elicitation(&state, "9");
    assert!(state.url_elicitations.lock().is_empty());
}

/// One prompt Stopped while the agent answers it with `error`; the turn's
/// recorded stop reason.
async fn stopped_prompt_ending(provider: &'static str, error: Value) -> String {
    let (state, sink) = activity_fixture(provider);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut command_rx,
                provider,
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        )
        .await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        command_tx
            .send(AgentCommand::Prompt(
                vec![ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("hi"),
                )],
                Some("first".into()),
                None,
            ))
            .unwrap();
        let prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(prompt["method"], "session/prompt");
        // The owner's Stop reaches the agent while it is settling the turn.
        command_tx.send(AgentCommand::Cancel).unwrap();
        let cancellation: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(cancellation["method"], "session/cancel");
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":prompt["id"],"error":error}),
        )
        .await;
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        drop(command_tx);
        phase.wait_for(|_| false).await.unwrap_err();
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok(), "{result:?}");
    })
    .await
    .expect("bounded stop fixture");
    let events = sink.hub.snapshot(SESSION).unwrap().0;
    events
        .iter()
        .rev()
        .find_map(|entry| match &entry.event {
            Event::TurnEnd { stop_reason, .. } => Some(stop_reason.clone()),
            _ => None,
        })
        .expect("the turn ended")
}

#[tokio::test]
async fn a_stop_racing_a_governed_refusal_keeps_the_refusal() {
    // A Stop while the Antigravity proxy settled a refusal ended the turn as
    // `Cancelled`, so the Controller never parked the refused account.
    let refusal = json!({
        "code": -32603,
        "message": "antigravity_backend_refusal:verification_required",
        "data": {
            "message": "Google asks to verify this Antigravity account.",
            "cowboy": {"antigravity_backend": {"class": "verification_required"}},
        },
    });
    let ending = stopped_prompt_ending("antigravity", refusal.clone()).await;
    assert!(
        ending.starts_with("error: antigravity_backend_refusal:verification_required"),
        "{ending}"
    );
    // The Controller governs only named-only Providers: the same reply from
    // any other adapter is still the Stop.
    assert_eq!(
        stopped_prompt_ending("claude-code", refusal).await,
        "Cancelled"
    );
    let ending = stopped_prompt_ending(
        "antigravity",
        json!({
            "code": -32603,
            "message": "antigravity_policy_violation:search_web",
            "data": {"cowboy": {"policy_violation": "search_web"}},
        }),
    )
    .await;
    assert!(
        ending.starts_with("error: antigravity_policy_violation:search_web"),
        "{ending}"
    );
    // Any other error after a Stop is still the Stop: a plain one, a proven
    // local rejection, other `cowboy` metadata, or a mismatched payload.
    for error in [
        json!({"code": -32603, "message": "boom"}),
        json!({
            "code": -32603,
            "message": "antigravity_prompt_rejected:image_answer",
            "data": {"cowboy": {
                "prompt_rejected": "image_answer",
                "antigravity_backend": {"class": "not_dispatched"},
            }},
        }),
        json!({"code": -32603, "message": "adapter failed", "data": {"cowboy": {"trace": 1}}}),
        json!({
            "code": -32603,
            "message": "antigravity_backend_refusal:rate_limited",
            "data": {"cowboy": {"antigravity_backend": {"class": "ok"}}},
        }),
    ] {
        assert_eq!(
            stopped_prompt_ending("antigravity", error).await,
            "Cancelled"
        );
    }
}

#[test]
fn child_terminal_tool_update_retires_only_matching_child_request() {
    let (state, sink) = fixture_state(false);

    let announce = |child_id: &str| {
        serde_json::from_value::<agent_client_protocol::v1::schema::SessionNotification>(json!({
            "sessionId": SESSION,
            "update": {
                "sessionUpdate": "subagent_update",
                "sessionId": child_id,
                "title": child_id,
                "status": "running"
            }
        }))
        .unwrap()
    };
    route_subagent_notification(&state, &announce("child-1"));
    route_subagent_notification(&state, &announce("child-2"));

    let (tx_c1, mut rx_c1) = tokio::sync::oneshot::channel();
    let (tx_c2, mut rx_c2) = tokio::sync::oneshot::channel();
    let (tx_root, mut rx_root) = tokio::sync::oneshot::channel();
    state.pending.lock().insert("req-c1".into(), tx_c1);
    state.pending.lock().insert("req-c2".into(), tx_c2);
    state.pending.lock().insert("req-root".into(), tx_root);
    state.elicitations.lock().insert("req-c1".into());
    state.elicitations.lock().insert("req-c2".into());
    state
        .pending_tools
        .lock()
        .insert("req-c1".into(), ("child-1".into(), "call_1".into()));
    state
        .pending_tools
        .lock()
        .insert("req-c2".into(), ("child-2".into(), "call_1".into()));
    state
        .pending_tools
        .lock()
        .insert("req-root".into(), (SESSION.to_owned(), "call_1".into()));

    let child_done: agent_client_protocol::v1::schema::SessionNotification =
        serde_json::from_value(json!({
            "sessionId": "child-1",
            "update": {
                "sessionUpdate": "tool_call_update",
                "toolCallId": "call_1",
                "status": "completed"
            }
        }))
        .unwrap();
    assert!(!route_subagent_notification(&state, &child_done));

    assert_eq!(rx_c1.try_recv().ok(), Some(None));
    assert!(rx_c2.try_recv().is_err());
    assert!(rx_root.try_recv().is_err());
    assert!(!state.pending.lock().contains_key("req-c1"));
    assert!(state.pending.lock().contains_key("req-c2"));
    assert!(state.pending.lock().contains_key("req-root"));
    assert!(!state.elicitations.lock().contains("req-c1"));

    let resolved: Vec<String> = sink
        .hub
        .history_page(SESSION, u64::MAX)
        .unwrap()
        .0
        .into_iter()
        .filter_map(|env| match env.event {
            Event::PermissionResolved {
                request_id,
                option_id: None,
            } => Some(request_id),
            _ => None,
        })
        .collect();
    assert_eq!(resolved, vec!["req-c1".to_owned()]);
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // End-to-end duplex ACP wire conformance for worker recycle.
async fn recycle_worker_reply_skips_running_exits_cleanly_and_requeues_undispatched_prompt() {
    let (state, sink) = activity_fixture("antigravity");
    sink.allow_requeue.store(true, Ordering::SeqCst);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "antigravity",
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        )
        .await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let text_blocks = |text: &str| {
            vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new(text),
            )]
        };
        command_tx
            .send(AgentCommand::Prompt(
                text_blocks("first prompt"),
                Some("cmid-first".into()),
                None,
            ))
            .unwrap();
        let first_prompt: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(first_prompt["method"], "session/prompt");

        // Enqueue TWO prompts while the first is in flight (before recycle arrives).
        command_tx
            .send(AgentCommand::TurnPrompt {
                turn_id: "turn-second".into(),
                command_id: "cmd-second".into(),
                acknowledged_uncertain_sequence: None,
                blocks: text_blocks("second prompt"),
                cmid: Some("cmid-second".into()),
            })
            .unwrap();
        // Give run_session a chance to accept the queued prompt onto prompt_lock.
        tokio::task::yield_now().await;
        command_tx
            .send(AgentCommand::TurnPrompt {
                turn_id: "turn-third".into(),
                command_id: "cmd-third".into(),
                acknowledged_uncertain_sequence: None,
                blocks: text_blocks("third prompt"),
                cmid: Some("cmid-third".into()),
            })
            .unwrap();

        // First prompt finishes requesting clean worker recycle.
        send_json(
            &mut writer,
            json!({
                "jsonrpc":"2.0",
                "id":first_prompt["id"],
                "result":{
                    "stopReason":"end_turn",
                    "_meta":{"cowboy":{"recycle_worker":true}}
                }
            }),
        )
        .await;

        // Keep command_tx alive: run_session MUST close cmd_rx before returning
        // and exit on recycle_notify without dispatching the queued prompts over ACP.
        let next = tokio::time::timeout(Duration::from_millis(500), lines.next_line()).await;
        assert!(
            matches!(next, Ok(Ok(None))),
            "recycling run_session must close ACP without dispatching queued prompt, got {next:?}"
        );
        // R3-#1: cmd_rx MUST already be closed so a racing send is rejected rather than acked and lost.
        assert!(
            command_tx
                .send(AgentCommand::TurnPrompt {
                    turn_id: "turn-late".into(),
                    command_id: "cmd-late".into(),
                    acknowledged_uncertain_sequence: None,
                    blocks: text_blocks("late prompt"),
                    cmid: Some("cmid-late".into()),
                })
                .is_err(),
            "cmd_rx must be closed before run_session finishes draining"
        );
        drop(command_tx);
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(
            result.is_ok(),
            "recycling run_session must exit Ok(()): {result:?}"
        );
    })
    .await
    .expect("bounded recycle conformance fixture");

    assert!(state.recycle_requested.load(Ordering::Acquire));
    assert!(state.recycle_error_detail.lock().is_none());
    // Verify the status NEVER returned to Running after Turn 1's Busy edge.
    let events = sink.hub.snapshot(SESSION).unwrap().0;
    let first_busy_idx = events
        .iter()
        .position(|e| {
            matches!(
                e.event,
                Event::Lifecycle {
                    status: Status::Busy,
                    ..
                }
            )
        })
        .expect("Turn 1 entered Busy");
    let running_after_busy = events[first_busy_idx + 1..].iter().any(|e| {
        matches!(
            e.event,
            Event::Lifecycle {
                status: Status::Running,
                ..
            }
        )
    });
    assert!(
        !running_after_busy,
        "recycling turn must never publish Status::Running"
    );
    let echoed_second = events
        .iter()
        .any(|e| e.cmid.as_deref() == Some("cmid-second"));
    assert!(
        !echoed_second,
        "undispatched queued prompt must never be echoed into transcript"
    );
    // R3-#19: Requeue calls happen in reverse arrival order (third then second)
    // so Hub::requeue_prompt's front-insertion restores exact [second, third] FIFO order.
    let requeued = sink.requeued_prompts.lock().clone();
    assert_eq!(requeued.len(), 2, "both queued prompts must be requeued");
    assert_eq!(requeued[0].0, "third prompt");
    assert_eq!(requeued[0].2.as_deref(), Some("cmid-third"));
    assert_eq!(requeued[1].0, "second prompt");
    assert_eq!(requeued[1].2.as_deref(), Some("cmid-second"));
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // End-to-end duplex ACP wire conformance for R3-#11, #14, #18.
async fn r3_initialize_clean_recycle_error_recycle_and_cancelled_error_usage() {
    // 1. R3-#14 & R3-#11: initialize advertises cleanRecycle v1; refusal error reply with
    //    recycle_worker:true overrides keep_worker_alive, records Crashed + recycle_error_detail,
    //    and exits run_session cleanly.
    let (state, sink) = activity_fixture("antigravity");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "antigravity",
                &startup,
            )
            .await
        },
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(
            initialize["params"]["_meta"][crate::acp_wrap_up::CLEAN_RECYCLE_CAPABILITY_KEY]["v"],
            json!(1),
            "initialize must advertise cleanRecycle capability v1"
        );
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        )
        .await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let text_blocks = |text: &str| {
            vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new(text),
            )]
        };
        command_tx
            .send(AgentCommand::Prompt(
                text_blocks("refusal+recycle"),
                Some("cmid-ref".into()),
                None,
            ))
            .unwrap();
        let p: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        // Reply with Antigravity refusal (which normally keeps worker alive) PLUS recycle_worker:true.
        send_json(
            &mut writer,
            json!({
                "jsonrpc":"2.0",
                "id":p["id"],
                "error":{
                    "code":-32001,
                    "message":"antigravity_refusal:rate_limited",
                    "data":{
                        "message":"Antigravity rate limited.",
                        "cowboy":{
                            "recycle_worker":true,
                            "antigravity_backend":{"class":"rate_limited","successes":0,"barrier":false,"prompts":1,"dispatches":1,"transient":0,"refusals":[]}
                        }
                    }
                }
            }),
        )
        .await;
        let next = tokio::time::timeout(Duration::from_millis(500), lines.next_line()).await;
        assert!(
            matches!(next, Ok(Ok(None))),
            "refusal with recycle_worker:true must close ACP instead of keeping stale worker alive, got {next:?}"
        );
        drop(command_tx);
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client, peer);
        assert!(result.is_ok());
    })
    .await
    .expect("bounded error-recycle fixture");
    assert!(state.recycle_requested.load(Ordering::Acquire));
    assert!(
        state.recycle_error_detail.lock().is_some(),
        "error-reply recycle must latch recycle_error_detail so run_agent publishes Crashed, not Exited(clean_recycle)"
    );
    assert_eq!(sink.hub.status(SESSION), Some(Status::Crashed));

    // 2. R3-#18: Stop arriving during retry (cancelled_during_retry) with a confirmed
    //    multi-attempt usage report on an error reply preserves TurnEnd.usage instead of None.
    let (state2, sink2) = activity_fixture("antigravity");
    let (client_io2, peer_io2) = tokio::io::duplex(64 * 1024);
    let (client_read2, client_write2) = tokio::io::split(client_io2);
    let (cancel_tx, mut cancel_rx) = mpsc::unbounded_channel();
    let (startup2, mut phase2) = watch::channel(StartupPhase::Initialize);
    let main_state2 = state2.clone();
    let client2 = Client.v1().connect_with(
        ByteStreams::new(client_write2.compat_write(), client_read2.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state2,
                cx,
                None.into(),
                PathBuf::from(CWD),
                &mut cancel_rx,
                "antigravity",
                &startup2,
            )
            .await
        },
    );
    let peer2 = async {
        let (reader, mut writer) = tokio::io::split(peer_io2);
        let mut lines = BufReader::new(reader).lines();
        let initialize: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":initialize["id"],"result":{"protocolVersion":1,"agentCapabilities":{}}}),
        )
        .await;
        let new: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        send_json(
            &mut writer,
            json!({"jsonrpc":"2.0","id":new["id"],"result":{"sessionId":NATIVE}}),
        )
        .await;
        phase2
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let (done_tx, done_rx) = oneshot::channel();
        cancel_tx
            .send(AgentCommand::Prompt(
                vec![ContentBlock::Text(
                    agent_client_protocol::v1::schema::TextContent::new("cancel with usage"),
                )],
                Some("cmid-cancel".into()),
                Some(done_tx),
            ))
            .unwrap();
        let p: Value = serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        cancel_tx.send(AgentCommand::Cancel).unwrap();
        // Wait for session/cancel notification to reach peer so cancelled_during_retry is latched.
        let cancel_msg: Value =
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap();
        assert_eq!(cancel_msg["method"], "session/cancel");
        // Reply with non-governed error carrying confirmed whole-turn `cowboy.turn_usage`.
        send_json(
            &mut writer,
            json!({
                "jsonrpc":"2.0",
                "id":p["id"],
                "error":{
                    "code":-32001,
                    "message":"antigravity_turn_error",
                    "data":{
                        "message":"cancelled after attempt 1",
                        "cowboy":{
                            "turn_usage":{"totalTokens":120,"inputTokens":90,"outputTokens":30}
                        }
                    }
                }
            }),
        )
        .await;
        let _ = done_rx.await;
        drop(cancel_tx);
    };
    tokio::time::timeout(Duration::from_secs(5), async {
        let (result, ()) = tokio::join!(client2, peer2);
        assert!(result.is_ok());
    })
    .await
    .expect("bounded cancelled-usage fixture");
    let events2 = sink2.hub.snapshot(SESSION).unwrap().0;
    let turn_end_usage = events2.iter().find_map(|env| match &env.event {
        Event::TurnEnd {
            stop_reason, usage, ..
        } if stop_reason == "Cancelled" => *usage,
        _ => None,
    });
    assert_eq!(
        turn_end_usage.map(|u| (u.total_tokens, u.input_tokens, u.output_tokens)),
        Some((120, 90, 30)),
        "cancelled_during_retry must pass validated error-data usage into durable TurnEnd"
    );
}

/// A model change can retire an option: Antigravity's Orchestrator offers no
/// thinking level. The replayed preference for it is skipped instead of
/// failing the prompt, and a mutation that already failed gates only the
/// prompt that waited for it, never every later prompt
/// (sess-1795622281782, 2026-12-03).
#[tokio::test]
#[allow(clippy::too_many_lines)] // One ACP transcript: retire, skip, reject, recover.
async fn retired_or_failed_config_never_blocks_later_prompts() {
    let (state, _sink) = fixture_state(true);
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let main_state = state.clone();
    let client = Client.v1().connect_with(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        async move |cx: ConnectionTo<Agent>| {
            run_session(
                &main_state,
                cx,
                Some(NATIVE.to_owned()).into(),
                PathBuf::from(CWD),
                &mut command_rx,
                "fixture-provider",
                &startup,
            )
            .await
        },
    );
    let model_only = json!([{"id":"model", "name":"Model", "type":"select",
        "currentValue":"saved-model",
        "options":[{"value":"old-model","name":"Old"},{"value":"saved-model","name":"Saved"}]}]);
    let peer = async {
        let (read, mut write) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(read).lines();
        let mut next = async || -> Value {
            serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
        };
        for method in ["initialize", "session/resume"] {
            let request = next().await;
            assert_eq!(request["method"], method);
            let result = if method == "initialize" {
                json!({"protocolVersion":1, "agentCapabilities":resume_and_load()})
            } else {
                json!({"configOptions":fixture_options("old-model", "high")})
            };
            send_json(
                &mut write,
                json!({"jsonrpc":"2.0", "id":request["id"], "result":result}),
            )
            .await;
        }
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let prompt = |text: &str, done| {
            AgentCommand::Prompt(
                vec![serde_json::from_value(json!({"type":"text", "text":text})).unwrap()],
                Some(text.to_owned()),
                Some(done),
            )
        };
        // Replay: the model switch retires the reasoning option.
        for (id, value) in [("model", "saved-model"), ("reasoning_effort", "high")] {
            command_tx
                .send(AgentCommand::SetConfigOption {
                    config_id: id.to_owned(),
                    value: json!(value),
                })
                .unwrap();
        }
        let (done, first) = oneshot::channel();
        command_tx.send(prompt("first", done)).unwrap();
        let request = next().await;
        assert_eq!(request["params"]["configId"], "model");
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0", "id":request["id"], "result":{
                "configOptions":model_only
            }}),
        )
        .await;
        // No set_config_option for the retired option: the prompt goes next.
        let request = next().await;
        assert_eq!(request["method"], "session/prompt", "{request}");
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0", "id":request["id"], "result":{"stopReason":"end_turn"}}),
        )
        .await;
        assert!(first.await.unwrap().is_ok());

        // A rejected mutation fails the prompt that waited for it ...
        command_tx
            .send(AgentCommand::SetConfigOption {
                config_id: "model".into(),
                value: json!("old-model"),
            })
            .unwrap();
        let (done, second) = oneshot::channel();
        command_tx.send(prompt("second", done)).unwrap();
        let request = next().await;
        assert_eq!(request["params"]["configId"], "model");
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0", "id":request["id"], "error":{
                "code":-32602, "message":"fixture refuses the model"
            }}),
        )
        .await;
        assert!(
            second
                .await
                .unwrap()
                .unwrap_err()
                .contains("fixture refuses")
        );

        // ... and never the prompts submitted after it was reported.
        let (done, third) = oneshot::channel();
        command_tx.send(prompt("third", done)).unwrap();
        let request = next().await;
        assert_eq!(request["method"], "session/prompt", "{request}");
        send_json(
            &mut write,
            json!({"jsonrpc":"2.0", "id":request["id"], "result":{"stopReason":"end_turn"}}),
        )
        .await;
        assert!(third.await.unwrap().is_ok());
        drop(command_tx);
        assert!(lines.next_line().await.unwrap().is_none());
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(5), async { tokio::join!(client, peer) })
            .await
            .unwrap();
    assert!(result.is_ok(), "{result:?}");
}

fn goal_wire(meta: Value) -> Value {
    let mut wire = json!({"jsonrpc":"2.0","method":"session/update","params":{
        "sessionId":NATIVE,"update":{"sessionUpdate":"session_info_update"}
    }});
    wire["params"]["update"]["_meta"] = meta;
    wire
}

fn goal_snapshot(status: &str) -> Value {
    json!({"cowboyGoal":{"status":status,"objective":"Finish the initial brief","tokenBudget":1000}})
}

fn goal_boundary(id: &str, phase: &str) -> Value {
    json!({"cowboyGoalTurn":{"turnId":id,"phase":phase,"stopReason":"end_turn"}})
}

#[test]
fn codex_delegation_goal_requires_the_creation_prompt_and_an_editable_session() {
    use crate::runtime_wire::delegation_goal::DelegationGoal;
    let goal = DelegationGoal {
        objective: "Finish the initial brief".into(),
        token_budget: Some(1000),
    };
    for (provider, managed, creation, allowed) in [
        ("codex", false, true, true),
        ("codex", false, false, false),
        ("codex", true, true, false),
        ("claude-code", false, true, false),
    ] {
        let (state, sink) = activity_fixture(provider);
        sink.managed_read_only.store(managed, Ordering::SeqCst);
        let cmid = if creation {
            format!("initial:{SESSION}")
        } else {
            "later-prompt".into()
        };
        let mut blocks = vec![goal.initial_block("Complete brief".into())];
        let taken = background_tasks::take_delegation_goal(&state, &mut blocks, Some(&cmid));
        assert_eq!(taken, allowed.then(|| goal.clone()));
        assert_eq!(
            serde_json::to_value(&blocks).unwrap(),
            json!([{"type":"text","text":"Complete brief"}])
        );
    }
}

#[test]
fn codex_goal_pins_are_owner_scoped_and_independent_of_live_terminals() {
    use crate::runtime_wire::delegation_goal::{GOAL_EVIDENCE_UPDATE, GoalStatus, goal_status};
    for provider in ["codex", "codex-custom", "claude-code"] {
        let (state, sink) = activity_fixture(provider);
        let notify = |native: &str, meta: Value| {
            let mut wire = goal_wire(meta);
            wire["params"]["sessionId"] = json!(native);
            let notif = serde_json::from_value(wire["params"].take()).unwrap();
            handle_session_notification(&state, &notif);
        };
        notify(NATIVE, json!({"cowboyBackgroundTasks":{"count":2}}));
        notify(NATIVE, goal_snapshot("active"));
        let expected = if provider == "claude-code" { 0 } else { 3 };
        assert_eq!(observed_background_tasks(&sink), expected);
        notify("other-thread", goal_snapshot("complete"));
        notify(NATIVE, goal_snapshot("unknown"));
        assert_eq!(observed_background_tasks(&sink), expected);
        for status in ["paused", "blocked", "limited", "complete", "cleared"] {
            notify(NATIVE, goal_snapshot(status));
            assert_eq!(observed_background_tasks(&sink), expected.saturating_sub(1));
            notify(NATIVE, goal_snapshot("active"));
            assert_eq!(observed_background_tasks(&sink), expected);
        }
        if provider != "claude-code" {
            notify(NATIVE, json!({"cowboyBackgroundTasks":{"count":0}}));
            assert_eq!(observed_background_tasks(&sink), 1);
        }
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        let states: Vec<_> = events
            .iter()
            .filter_map(|event| match &event.event {
                Event::Update { update } if update["sessionUpdate"] == GOAL_EVIDENCE_UPDATE => {
                    goal_status(update)
                }
                _ => None,
            })
            .collect();
        if provider == "claude-code" {
            assert!(states.is_empty());
        } else {
            assert_eq!(states.last(), Some(&GoalStatus::Active));
            assert_eq!(states.len(), 11);
        }
    }
}

async fn read_goal_request<R: tokio::io::AsyncBufRead + Unpin>(
    lines: &mut tokio::io::Lines<R>,
) -> Value {
    serde_json::from_str(&lines.next_line().await.unwrap().unwrap()).unwrap()
}

async fn reply_goal_request(
    writer: &mut (impl AsyncWrite + Unpin),
    request: &Value,
    result: Value,
) {
    send_json(
        writer,
        json!({"jsonrpc":"2.0","id":request["id"],"result":result}),
    )
    .await;
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // The interleaved native goal and prompted turn share one wire.
async fn codex_delegation_goal_keeps_ledger_turn_open_and_clears_on_terminal_report() {
    use crate::runtime_wire::delegation_goal::DelegationGoal;
    let (state, sink) = activity_fixture("codex");
    let (client_io, peer_io) = tokio::io::duplex(128 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let (observed_tx, mut observed_rx) = watch::channel(0_usize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notif: SessionNotification, _: ConnectionTo<Agent>| -> Result<(), Error> {
                handle_session_notification(&notifications, &notif);
                observed_tx.send_modify(|count| *count += 1);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "codex",
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize = read_goal_request(&mut lines).await;
        assert_eq!(initialize["method"], "initialize");
        reply_goal_request(
            &mut writer,
            &initialize,
            json!({"protocolVersion":1,"agentCapabilities":{}}),
        )
        .await;
        let new = read_goal_request(&mut lines).await;
        assert_eq!(new["method"], "session/new");
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        let goal = DelegationGoal {
            objective: "Finish the initial brief".into(),
            token_budget: Some(1000),
        };
        let brief = "x".repeat(64 * 1024);
        command_tx
            .send(AgentCommand::Prompt(
                vec![goal.initial_block(brief.clone())],
                Some(format!("initial:{SESSION}")),
                None,
            ))
            .unwrap();
        let prompt = read_goal_request(&mut lines).await;
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["_meta"]["cowboyGoal"], json!(goal));
        assert_eq!(
            prompt["params"]["prompt"],
            json!([{"type":"text","text":brief}])
        );

        for (index, update) in [
            goal_wire(goal_snapshot("active")),
            goal_wire(goal_boundary("native-1", "started")),
            notification(NATIVE, "agent_message_chunk", "Still implementing"),
            goal_wire(goal_boundary("native-1", "completed")),
        ]
        .into_iter()
        .enumerate()
        {
            send_json(&mut writer, update).await;
            observed_rx.wait_for(|count| *count > index).await.unwrap();
        }
        reply_goal_request(&mut writer, &prompt, json!({"stopReason":"end_turn"})).await;
        // The first native turn ended, but the goal still owns the original
        // command's execution ledger, never a second prompt command.
        tokio::task::yield_now().await;
        assert!(sink.prompt_completions.lock().is_empty());
        assert_eq!(observed_background_tasks(&sink), 1);
        assert_eq!(observed_status(&sink), Status::Busy);

        for (index, update) in [
            goal_wire(goal_boundary("native-2", "started")),
            notification(NATIVE, "agent_message_chunk", "Cannot continue.\nSTA"),
            notification(
                NATIVE,
                "agent_message_chunk",
                "TUS: needs_context\nQUESTION: choose",
            ),
            goal_wire(goal_boundary("native-2", "completed")),
        ]
        .into_iter()
        .enumerate()
        {
            send_json(&mut writer, update).await;
            observed_rx
                .wait_for(|count| *count > index + 4)
                .await
                .unwrap();
        }
        let clear = read_goal_request(&mut lines).await;
        assert_eq!(clear["method"], "_session/goal");
        assert_eq!(
            clear["params"],
            json!({"sessionId":NATIVE,"action":"clear"})
        );
        // Codex's scheduler may already have started another continuation
        // before the clear round trip. It must not spin after the report.
        send_json(&mut writer, goal_wire(goal_boundary("late", "started"))).await;
        observed_rx.wait_for(|count| *count == 9).await.unwrap();
        reply_goal_request(&mut writer, &clear, json!({})).await;
        let cancel = read_goal_request(&mut lines).await;
        assert_eq!(cancel["method"], "session/cancel");
        send_json(&mut writer, goal_wire(goal_boundary("late", "completed"))).await;
        observed_rx.wait_for(|count| *count == 10).await.unwrap();
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        assert_eq!(sink.prompt_starts.lock().len(), 1);
        assert_eq!(sink.prompt_completions.lock().len(), 1);
        assert_eq!(observed_background_tasks(&sink), 0);
        assert!(!state.activity.lock().native_goal_active);
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.event, Event::TurnEnd { .. }))
                .count(),
            1
        );
        let echo = events
            .iter()
            .find_map(|event| match &event.event {
                Event::Update { update } if update["sessionUpdate"] == "user_message_chunk" => {
                    Some(update)
                }
                _ => None,
            })
            .unwrap();
        assert_eq!(echo["content"]["text"], brief);
        assert!(echo["content"]["_meta"]["cowboyDelegationGoal"].is_null());
        drop(command_tx);
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(8), async { tokio::join!(client, peer) })
            .await
            .expect("goal lifecycle completed");
    result.unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn codex_goal_is_cleared_on_cancel_and_connection_close() {
    let (state, sink) = activity_fixture("codex");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let (observed_tx, mut observed_rx) = watch::channel(0_usize);
    let notifications = state.clone();
    let main_state = state.clone();
    let client = Client
        .v1()
        .on_receive_notification(
            async move |notif: SessionNotification, _: ConnectionTo<Agent>| -> Result<(), Error> {
                handle_session_notification(&notifications, &notif);
                observed_tx.send_modify(|count| *count += 1);
                Ok(())
            },
            agent_client_protocol::on_receive_notification!(),
        )
        .connect_with(
            ByteStreams::new(client_write.compat_write(), client_read.compat()),
            async move |cx: ConnectionTo<Agent>| {
                run_session(
                    &main_state,
                    cx,
                    None.into(),
                    PathBuf::from(CWD),
                    &mut command_rx,
                    "codex",
                    &startup,
                )
                .await
            },
        );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize = read_goal_request(&mut lines).await;
        reply_goal_request(
            &mut writer,
            &initialize,
            json!({"protocolVersion":1,"agentCapabilities":{}}),
        )
        .await;
        let new = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();
        send_json(&mut writer, goal_wire(goal_snapshot("active"))).await;
        observed_rx.wait_for(|count| *count == 1).await.unwrap();
        assert_eq!(observed_background_tasks(&sink), 1);
        command_tx.send(AgentCommand::Cancel).unwrap();
        let cancel = read_goal_request(&mut lines).await;
        assert_eq!(cancel["method"], "session/cancel");
        let clear = read_goal_request(&mut lines).await;
        assert_eq!(clear["method"], "_session/goal");
        assert_eq!(
            clear["params"],
            json!({"sessionId":NATIVE,"action":"clear"})
        );
        reply_goal_request(&mut writer, &clear, json!({})).await;
        while state.activity.lock().native_goal_active {
            tokio::task::yield_now().await;
        }
        assert_eq!(observed_background_tasks(&sink), 0);
        send_json(&mut writer, goal_wire(goal_snapshot("active"))).await;
        observed_rx.wait_for(|count| *count == 2).await.unwrap();
        drop(command_tx); // Shutdown/hibernation also clears, even without Cancel.
        let clear = read_goal_request(&mut lines).await;
        assert_eq!(clear["method"], "_session/goal");
        reply_goal_request(&mut writer, &clear, json!({})).await;
        while state.activity.lock().native_goal_active {
            tokio::task::yield_now().await;
        }
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(8), async { tokio::join!(client, peer) })
            .await
            .expect("goal shutdown completed");
    result.unwrap();
    assert!(!state.activity.lock().native_goal_active);
    assert_eq!(observed_background_tasks(&sink), 0);
}

fn v2_goal_update(update: Value) -> Value {
    let mut wire = json!({"jsonrpc":"2.0","method":"session/update","params":{"sessionId":NATIVE}});
    wire["params"]["update"] = update;
    wire
}

fn v2_goal_running() -> Value {
    v2_goal_update(json!({"sessionUpdate":"state_update","state":"running","background":[]}))
}

fn v2_goal_idle(stop_reason: &str, total: u64) -> Value {
    v2_goal_update(json!({
        "sessionUpdate":"state_update","state":"idle","background":[],"stopReason":stop_reason,
        "_meta":{"quota":{"model_usage":[{"model":"fixture","token_count":{"totalTokens":total}}]}}
    }))
}

fn v2_goal_message(id: &str, text: &str) -> Value {
    v2_goal_update(json!({"sessionUpdate":"agent_message_chunk","messageId":id,
        "content":{"type":"text","text":text}}))
}

#[tokio::test]
async fn codex_v2_delegation_goal_keeps_ledger_open_and_clears_on_terminal_report() {
    drive_v2_delegation_goal(false).await;
}

#[tokio::test]
async fn codex_v2_delegation_goal_stop_clears_and_settles_cancelled() {
    drive_v2_delegation_goal(true).await;
}

#[allow(clippy::too_many_lines)] // One real v2 connection, including the autonomous goal's Stop/clear.
async fn drive_v2_delegation_goal(cancelled: bool) {
    use crate::runtime_wire::delegation_goal::DelegationGoal;
    let (state, sink) = activity_fixture("codex");
    let runtime = Arc::new(v2_protocol::Session::default());
    let (client_io, peer_io) = tokio::io::duplex(128 * 1024);
    let (client_read, client_write) = tokio::io::split(client_io);
    let (command_tx, mut command_rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let downgrade = AtomicBool::new(false);
    let client = v2_protocol::connect(
        ByteStreams::new(client_write.compat_write(), client_read.compat()),
        &state,
        NativeStart::New,
        PathBuf::from(CWD),
        &mut command_rx,
        &startup,
        Arc::clone(&runtime),
        &downgrade,
    );
    let peer = async {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let initialize = read_goal_request(&mut lines).await;
        assert_eq!(initialize["method"], "initialize");
        assert_eq!(initialize["params"]["protocolVersion"], 2);
        reply_goal_request(&mut writer, &initialize, json!({
            "protocolVersion":2,"info":{"name":"goal-fixture","version":"1"},"capabilities":{"session":{}}
        })).await;
        let new = read_goal_request(&mut lines).await;
        assert_eq!(new["method"], "session/new");
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase
            .wait_for(|phase| *phase == StartupPhase::Ready)
            .await
            .unwrap();

        let goal = DelegationGoal {
            objective: "Finish the initial brief".into(),
            token_budget: Some(1000),
        };
        let brief = "x".repeat(64 * 1024);
        let turn = "goal-ledger-turn";
        let cmid = format!("initial:{SESSION}");
        command_tx
            .send(AgentCommand::TurnPrompt {
                turn_id: turn.into(),
                command_id: "goal-creation-command".into(),
                acknowledged_uncertain_sequence: None,
                blocks: vec![goal.initial_block(brief.clone())],
                cmid: Some(cmid.clone()),
            })
            .unwrap();
        let prompt = read_goal_request(&mut lines).await;
        assert_eq!(prompt["method"], "session/prompt");
        assert_eq!(prompt["params"]["_meta"]["cowboyGoal"], json!(goal));
        assert_eq!(
            prompt["params"]["prompt"],
            json!([{"type":"text","text":brief}])
        );
        assert!(prompt["params"]["idempotencyKey"].is_string());
        assert_eq!(&*sink.opened_turns.lock(), &[turn.to_owned()]);

        send_json(&mut writer, v2_goal_running()).await;
        reply_goal_request(
            &mut writer,
            &prompt,
            json!({"messageId":"inserted-creation"}),
        )
        .await;
        for update in [
            goal_wire(goal_snapshot("active")),
            goal_wire(goal_boundary("native-1", "started")),
            v2_goal_update(json!({"sessionUpdate":"usage_update","used":10,"size":10000})),
            v2_goal_message("answer-1", "Still implementing"),
            goal_wire(goal_boundary("native-1", "completed")),
            v2_goal_idle("end_turn", 10),
        ] {
            send_json(&mut writer, update).await;
        }
        while runtime.has_open_run() {
            tokio::task::yield_now().await;
        }
        // StateUpdate::Idle settled the native run, not the Cowboy creation
        // command. The goal may be idle between turns but still owns tools.
        assert!(runtime.has_pending());
        assert!(state.current_prompt().is_some());
        assert!(sink.ended_turns.lock().is_empty());
        assert!(sink.prompt_completions.lock().is_empty());
        assert_eq!(observed_background_tasks(&sink), 1);
        assert_eq!(observed_status(&sink), Status::Busy);
        assert!(!state.activity.lock().native_busy);

        send_json(&mut writer, goal_wire(goal_boundary("native-2", "started"))).await;
        send_json(&mut writer, v2_goal_running()).await;
        while !state.activity.lock().native_busy {
            tokio::task::yield_now().await;
        }
        assert!(runtime.has_pending());
        assert_eq!(observed_status(&sink), Status::Busy);
        assert!(sink.ended_turns.lock().is_empty());

        if cancelled {
            command_tx.send(AgentCommand::Cancel).unwrap();
        } else {
            for update in [
                v2_goal_message("answer-2", "Finished.\nSTA"),
                v2_goal_message("answer-2", "TUS: done"),
                goal_wire(goal_boundary("native-2", "completed")),
                v2_goal_idle("end_turn", 20),
            ] {
                send_json(&mut writer, update).await;
            }
        }
        let mut cancel_seen = false;
        let clear = loop {
            let request = read_goal_request(&mut lines).await;
            if cancelled && request["method"] == "session/cancel" {
                cancel_seen = true;
                continue;
            }
            assert_eq!(request["method"], "_session/goal");
            break request;
        };
        assert_eq!(
            clear["params"],
            json!({"sessionId":NATIVE,"action":"clear"})
        );
        assert_eq!(cancel_seen, cancelled);
        assert!(sink.ended_turns.lock().is_empty());
        send_json(&mut writer, goal_wire(goal_snapshot("cleared"))).await;
        if cancelled {
            send_json(
                &mut writer,
                goal_wire(goal_boundary("native-2", "completed")),
            )
            .await;
            send_json(&mut writer, v2_goal_idle("cancelled", 20)).await;
        }
        reply_goal_request(&mut writer, &clear, json!({})).await;
        while runtime.has_pending() || runtime.has_open_run() || state.current_prompt().is_some() {
            tokio::task::yield_now().await;
        }
        let stop = if cancelled { "Cancelled" } else { "EndTurn" };
        assert_eq!(
            &*sink.prompt_completions.lock(),
            &[(Some(cmid), stop.into())]
        );
        assert_eq!(
            &*sink.ended_turns.lock(),
            &[(Some(turn.into()), stop.into())]
        );
        assert_eq!(&*sink.opened_turns.lock(), &[turn.to_owned()]);
        assert_eq!(observed_background_tasks(&sink), 0);
        assert_eq!(observed_status(&sink), Status::Running);
        assert!(!state.activity.lock().native_goal_active);
        assert!(!state.activity.lock().native_busy);
        let meta = sink.hub.session_info(SESSION).unwrap().meta;
        let usage = meta.usage.unwrap();
        assert_eq!(usage.raw["_cowboy"]["modelUsage"][0]["totalTokens"], 30);
        assert_eq!(usage.raw["_cowboy"]["modelUsage"][0]["turns"], 2);
        let events = sink.hub.snapshot(SESSION).unwrap().0;
        assert_eq!(
            events
                .iter()
                .filter(|event| matches!(event.event, Event::TurnEnd { .. }))
                .count(),
            1
        );
        drop(command_tx);
    };
    let (result, ()) =
        tokio::time::timeout(Duration::from_secs(8), async { tokio::join!(client, peer) })
            .await
            .expect("ACP v2 goal lifecycle completed");
    result.unwrap();
    assert!(!downgrade.load(Ordering::Acquire));
}

#[tokio::test]
#[allow(clippy::too_many_lines)] // One peer keeps the main prompt open across all four side RPCs.
async fn btw_during_prompt_streams_completes_cancels_and_discards_independently() {
    use crate::runtime_wire::BtwEventPayload as Side;
    let (state, sink) = activity_fixture("fixture-provider");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (reader, writer) = tokio::io::split(client_io);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let client = v1_connection::connect(
        ByteStreams::new(writer.compat_write(), reader.compat()),
        &state,
        None.into(),
        PathBuf::from(CWD),
        &mut rx,
        "fixture-provider",
        &startup,
    );
    let peer = async move {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let init = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer,&init,json!({"protocolVersion":1,"agentCapabilities":{"_meta":{"cowboy/sideQuestion":{"version":1,"streaming":true,"multiTurn":true,"cancel":true,"promote":false}}}})).await;
        let new = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase.wait_for(|v| *v == StartupPhase::Ready).await.unwrap();
        assert!(
            sink.hub
                .session_info(SESSION)
                .unwrap()
                .meta
                .btw
                .unwrap()
                .streaming
        );
        tx.send(AgentCommand::Prompt(
            vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new("main"),
            )],
            None,
            None,
        ))
        .unwrap();
        let main = read_goal_request(&mut lines).await;
        assert_eq!(main["method"], "session/prompt");
        let before = sink.hub.snapshot(SESSION).unwrap().0.len();
        let mut stream = sink.hub.subscribe();
        let ask = |id: &str| AgentCommand::BtwAsk {
            command_id: id.into(),
            request_id: id.into(),
            conversation_id: "c".into(),
            question: "private".into(),
            history: vec![],
        };
        tx.send(ask("r")).unwrap();
        let first = read_goal_request(&mut lines).await;
        assert_eq!(first["method"], "_session/side_question");
        assert_eq!(first["params"]["sessionId"], NATIVE);
        send_json(&mut writer,json!({"jsonrpc":"2.0","method":"_session/side_question/update","params":{"sessionId":NATIVE,"requestId":"r","conversationId":"c","kind":"delta","text":"part"}})).await;
        loop {
            if let crate::core::Outbound::BtwEvent {
                event: Side::Delta { text },
                ..
            } = stream.recv().await.unwrap().outbound()
            {
                assert_eq!(text, "part");
                break;
            }
        }
        reply_goal_request(
            &mut writer,
            &first,
            json!({"requestId":"r","conversationId":"c","answer":"private reply"}),
        )
        .await;
        loop {
            if let crate::core::Outbound::BtwEvent {
                event: Side::Completed { answer, .. },
                ..
            } = stream.recv().await.unwrap().outbound()
            {
                assert_eq!(answer, "private reply");
                break;
            }
        }
        tx.send(ask("s")).unwrap();
        let second = read_goal_request(&mut lines).await;
        assert_eq!(second["method"], "_session/side_question");
        tx.send(AgentCommand::BtwCancel {
            command_id: "cancel".into(),
            request_id: "s".into(),
            conversation_id: "c".into(),
        })
        .unwrap();
        let cancel = read_goal_request(&mut lines).await;
        assert_eq!(cancel["method"], "_session/side_question/cancel");
        reply_goal_request(&mut writer, &cancel, json!({"cancelled":true})).await;
        loop {
            if matches!(
                stream.recv().await.unwrap().outbound(),
                crate::core::Outbound::BtwEvent {
                    event: Side::Cancelled,
                    ..
                }
            ) {
                break;
            }
        }
        reply_goal_request(
            &mut writer,
            &second,
            json!({"requestId":"s","conversationId":"c","answer":"late"}),
        )
        .await;
        tx.send(AgentCommand::BtwDiscard {
            command_id: "discard".into(),
            conversation_id: "c".into(),
        })
        .unwrap();
        let discard = read_goal_request(&mut lines).await;
        assert_eq!(discard["method"], "_session/side_question/discard");
        reply_goal_request(&mut writer, &discard, json!({"discarded":true})).await;
        assert_eq!(sink.prompt_starts.lock().len(), 1);
        assert!(sink.prompt_completions.lock().is_empty());
        assert_eq!(observed_status(&sink), Status::Busy);
        assert_eq!(sink.hub.snapshot(SESSION).unwrap().0.len(), before);
        reply_goal_request(&mut writer, &main, json!({"stopReason":"end_turn"})).await;
        while sink.prompt_completions.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        while let Ok(frame) = stream.try_recv() {
            assert!(!matches!(
                frame.outbound(),
                crate::core::Outbound::BtwEvent { .. }
            ));
        }
        drop(tx);
        tokio::task::yield_now().await;
    };
    tokio::time::timeout(Duration::from_secs(10), async {
        let (result, ()) = tokio::join!(client, peer);
        result.unwrap();
    })
    .await
    .unwrap();
}

#[tokio::test]
async fn btw_v2_during_turn_prompt_uses_the_same_extension() {
    let (state, sink) = activity_fixture("codex");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (reader, writer) = tokio::io::split(client_io);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let downgrade = AtomicBool::new(false);
    let client = v2_protocol::connect(
        ByteStreams::new(writer.compat_write(), reader.compat()),
        &state,
        NativeStart::New,
        PathBuf::from(CWD),
        &mut rx,
        &startup,
        Arc::default(),
        &downgrade,
    );
    let peer = async move {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let init = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer,&init,json!({"protocolVersion":2,"info":{"name":"fixture","version":"1"},"capabilities":{"session":{},"_meta":{"cowboy/sideQuestion":{"version":1,"streaming":true,"multiTurn":true,"cancel":true,"promote":false}}}})).await;
        let new = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase.wait_for(|v| *v == StartupPhase::Ready).await.unwrap();
        tx.send(AgentCommand::TurnPrompt {
            command_id: "turn".into(),
            turn_id: "turn".into(),
            acknowledged_uncertain_sequence: None,
            blocks: vec![ContentBlock::Text(
                agent_client_protocol::v1::schema::TextContent::new("main"),
            )],
            cmid: None,
        })
        .unwrap();
        let main = read_goal_request(&mut lines).await;
        assert_eq!(main["method"], "session/prompt");
        send_json(&mut writer, v2_goal_running()).await;
        let mut stream = sink.hub.subscribe();
        tx.send(AgentCommand::BtwAsk {
            command_id: "cmd".into(),
            request_id: "r".into(),
            conversation_id: "c".into(),
            question: "why".into(),
            history: vec![],
        })
        .unwrap();
        let ask = read_goal_request(&mut lines).await;
        assert_eq!(ask["method"], "_session/side_question");
        reply_goal_request(
            &mut writer,
            &ask,
            json!({"requestId":"r","conversationId":"c","answer":"reply","synthetic":true}),
        )
        .await;
        loop {
            if matches!(
                stream.recv().await.unwrap().outbound(),
                crate::core::Outbound::BtwEvent {
                    event: crate::runtime_wire::BtwEventPayload::Completed {
                        synthetic: true,
                        ..
                    },
                    ..
                }
            ) {
                break;
            }
        }
        assert!(sink.ended_turns.lock().is_empty());
        reply_goal_request(&mut writer, &main, json!({"messageId":"main"})).await;
        send_json(&mut writer, v2_goal_idle("end_turn", 1)).await;
        while sink.ended_turns.lock().is_empty() {
            tokio::task::yield_now().await;
        }
        drop(tx);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(client, peer)
    })
    .await
    .unwrap();
    result.unwrap();
}

#[tokio::test]
async fn btw_grok_followup_and_method_not_found_are_isolated() {
    let (state, sink) = activity_fixture("fixture-provider");
    let (client_io, peer_io) = tokio::io::duplex(64 * 1024);
    let (reader, writer) = tokio::io::split(client_io);
    let (tx, mut rx) = mpsc::unbounded_channel();
    let (startup, mut phase) = watch::channel(StartupPhase::Initialize);
    let client = v1_connection::connect(
        ByteStreams::new(writer.compat_write(), reader.compat()),
        &state,
        NativeStart::New,
        PathBuf::from(CWD),
        &mut rx,
        "fixture-provider",
        &startup,
    );
    let peer = async move {
        let (reader, mut writer) = tokio::io::split(peer_io);
        let mut lines = BufReader::new(reader).lines();
        let init = read_goal_request(&mut lines).await;
        reply_goal_request(
            &mut writer,
            &init,
            json!({"protocolVersion":1,"_meta":{"grokShell":true},"agentCapabilities":{}}),
        )
        .await;
        let new = read_goal_request(&mut lines).await;
        reply_goal_request(&mut writer, &new, json!({"sessionId":NATIVE})).await;
        phase.wait_for(|v| *v == StartupPhase::Ready).await.unwrap();
        let mut stream = sink.hub.subscribe();
        for id in ["a", "b"] {
            tx.send(AgentCommand::BtwAsk {
                command_id: id.into(),
                request_id: id.into(),
                conversation_id: "c".into(),
                question: "more".into(),
                history: vec![crate::runtime_wire::BtwExchange {
                    question: "why".into(),
                    answer: "because".into(),
                }],
            })
            .unwrap();
            let req = read_goal_request(&mut lines).await;
            assert_eq!(req["method"], "_x.ai/btw");
            assert_eq!(
                req["params"],
                json!({"sessionId":NATIVE,"question":"Q: why\nA: because\nQ: more"})
            );
            if id == "a" {
                reply_goal_request(&mut writer, &req, json!({"response":"more detail"})).await;
            } else {
                send_json(&mut writer,json!({"jsonrpc":"2.0","id":req["id"],"error":{"code":-32601,"message":"Method not found"}})).await;
            }
            loop {
                if let crate::core::Outbound::BtwEvent { event, .. } =
                    stream.recv().await.unwrap().outbound()
                {
                    use crate::runtime_wire::BtwEventPayload as Side;
                    match event {
                        Side::Started => continue,
                        Side::Completed { answer, .. } if id == "a" => {
                            assert_eq!(answer, "more detail");
                        }
                        Side::Error { message } if id == "b" => {
                            assert!(message.contains("do not work"));
                        }
                        other => panic!("{other:?}"),
                    }
                    break;
                }
            }
        }
        assert!(sink.hub.session_info(SESSION).unwrap().meta.btw.is_none());
        assert!(sink.prompt_starts.lock().is_empty());
        drop(tx);
    };
    let (result, ()) = tokio::time::timeout(Duration::from_secs(10), async {
        tokio::join!(client, peer)
    })
    .await
    .unwrap();
    result.unwrap();
}
