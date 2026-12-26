use super::*;
use crate::agent_model::{SessionUsage, Status, TurnUsage};
use crate::agent_sink::AgentSink;
use crate::provider::LaunchSpec;
use std::collections::{BTreeSet, HashMap};
use std::sync::mpsc as blocking;
use std::time::Duration;

const ADAPTER: &str = r"
import hashlib, json, os, sys, time
from pathlib import Path

scenario = sys.argv[1]
startup = scenario.startswith('startup-')
supports_options = scenario == 'startup-options' or scenario.startswith('lost-')
log = Path('protocol.jsonl')
replacement = log.exists()
version = None

def send(**frame):
    print(json.dumps(dict(jsonrpc='2.0', **frame)), flush=True)

def update(**params):
    send(method='session/update', params=dict(sessionId='fixture-native', update=params))

def state(activity, **fields):
    fields.setdefault('background', [])
    update(sessionUpdate='state_update', state=activity, **fields)

def goal(status):
    update(sessionUpdate='session_info_update', _meta=dict(cowboyGoal=dict(
        status=status, objective='Complete fixture')))

def boundary(turn, phase):
    update(sessionUpdate='session_info_update', _meta=dict(cowboyGoalTurn=dict(
        turnId=turn, phase=phase)))

def answer(text, message_id):
    update(sessionUpdate='agent_message_chunk', messageId=message_id,
        content=dict(type='text', text=text))

def select(config_id, current, choices):
    return dict(configId=config_id, name=config_id, type='select', currentValue=current,
        options=[dict(value=value, name=value) for value in choices])

startup_config = [
    select('model', 'fixture', ['fixture', 'preferred']),
    select('reasoning_effort', 'medium', ['medium', 'high']),
    select('mode', 'default', ['default', 'agent-full-access', 'bypassPermissions']),
    dict(configId='enabled', name='Enabled', type='boolean', currentValue=False),
]

def apply_config(initial):
    ids = [entry['configId'] for entry in initial]
    assert len(set(ids)) == len(ids), initial
    for entry in initial:
        for option in startup_config:
            if entry['configId'] == option['configId']:
                option['currentValue'] = entry['value']

for line in sys.stdin:
    request = json.loads(line)
    method = request.get('method')
    if method is None:
        continue
    params = request.get('params', {})
    identifier = request.get('id')
    with log.open('a') as output:
        output.write(json.dumps(dict(pid=os.getpid(), method=method,
            version=params.get('protocolVersion'), key=params.get('idempotencyKey'),
            replay=params.get('replayFrom'), terminal=params.get('terminalId'),
            params=params)) + '\n')
    if method == 'initialize':
        version = params['protocolVersion']
        if version == 1 or scenario == 'lower-version':
            send(id=identifier, result=dict(protocolVersion=1, agentCapabilities={}))
        elif scenario in ['explicit-v1', 'only-newer']:
            supported = [1] if scenario == 'explicit-v1' else [3]
            send(id=identifier, error=dict(code=-32022, message='incompatible fixture',
                data=dict(requested=2, supported=supported)))
        elif scenario == 'malformed':
            send(id=identifier, result=dict(protocolVersion=2, info=False))
        else:
            session = dict(options={}) if supports_options else {}
            if startup:
                session['fork'] = {}
            send(id=identifier, result=dict(protocolVersion=2,
                info=dict(name='fixture', version='1'), capabilities=dict(session=session)))
    elif startup and method in ['session/new', 'session/resume', 'session/fork']:
        if not supports_options:
            assert 'configOptions' not in params, params
        apply_config(params.get('configOptions', []))
        if method == 'session/resume':
            assert params['sessionId'] == 'fixture-native', params
            state('idle')
            send(id=identifier, result=dict(configOptions=startup_config))
        else:
            if method == 'session/fork':
                assert params['sessionId'] == 'fixture-source', params
            send(id=identifier, result=dict(sessionId='fixture-native', configOptions=startup_config))
    elif startup and method == 'session/set_config_option':
        apply_config([params])
        send(id=identifier, result=dict(configOptions=startup_config))
    elif method == 'session/new':
        config = [dict(configId='model', name='Model', type='select', currentValue='fixture',
            options=[dict(value='fixture', name='Fixture')])]
        send(id=identifier, result=dict(sessionId='fixture-native',
            **(dict(configOptions=config) if version == 2 else {})))
    elif method == 'session/resume':
        assert replacement and params['sessionId'] == 'fixture-native', params
        if params.get('replayFrom'):
            assert scenario in ['lost-ack', 'lost-unconfirmed']
            assert params['replayFrom']['type'] == 'start'
            previous = [json.loads(line) for line in log.read_text().splitlines()]
            key = next(frame['key'] for frame in previous if frame['method'] == 'session/prompt')
            scoped_key = json.dumps([params['sessionId'], key], separators=(',', ':')).encode()
            retained_id = 'acp-prompt-v1:' + hashlib.sha256(scoped_key).hexdigest()
            update(sessionUpdate='user_message_chunk',
                messageId=retained_id if scenario == 'lost-ack' else 'some-other-insertion',
                content=dict(type='text', text='fixture'))
            state('idle', stopReason='cancelled')
            update(sessionUpdate='replay_complete')
            state('idle', stopReason='end_turn')
        elif scenario.startswith('goal-lost-'):
            # No replay of old turn markers; only current goal/foreground authority.
            goal('active')
            state('running' if scenario == 'goal-lost-continuation' else 'idle')
        else:
            assert scenario == 'lost-idle'
            state('idle')
        send(id=identifier, result={})
        if scenario.startswith('goal-lost-'):
            while not Path('resume-ready').exists():
                time.sleep(0.01)
            if scenario != 'goal-lost-continuation':
                boundary('native-2', 'started')
                state('running')
            answer('STATUS: done', 'continuation')
            boundary('native-2', 'completed')
            state('idle', stopReason='end_turn')
    elif method == 'session/prompt':
        if version == 1:
            send(id=identifier, result=dict(stopReason='end_turn'))
            continue
        assert params['idempotencyKey'], params
        assert not replacement
        state('running')
        if scenario in ['lost-ack', 'lost-unconfirmed']:
            sys.exit(0)
        send(id=identifier, result=dict(messageId='insertion'))
        if scenario.startswith('goal-lost-'):
            assert params['_meta']['cowboyGoal']['objective'] == 'Complete fixture'
            assert params['prompt'] == [dict(type='text', text='fixture')]
            goal('active')
            boundary('native-1', 'started')
            answer('Still working', 'first')
            boundary('native-1', 'completed')
            if scenario != 'goal-lost-first-idle':
                state('idle', stopReason='end_turn')
            if scenario == 'goal-lost-continuation':
                boundary('native-2', 'started')
                state('running')
            # Let Cowboy consume all preceding wire updates before losing the
            # process. At this point the creation command must still be open.
            answer('fixture-disconnect', 'before-disconnect')
            while not Path('disconnect').exists():
                time.sleep(0.01)
            sys.exit(0)
        if scenario == 'lost-idle':
            update(sessionUpdate='agent_message_chunk', messageId='answer',
                content=dict(type='text', text='before disconnect'))
            sys.exit(0)
        if scenario == 'sibling-pins':
            update(sessionUpdate='subagent_update', sessionId='child-b', title='Child B',
                state=dict(state='idle', background=[dict(type='terminal', terminalId='terminal-b')]))
            update(sessionUpdate='subagent_update', sessionId='child-a', title='Child A',
                state=dict(state='idle', background=[]))
        if scenario == 'cancel-terminal':
            update(sessionUpdate='terminal_update', terminalId='task-a',
                capabilities=dict(cancel={}))
            update(sessionUpdate='terminal_update', terminalId='task-b',
                capabilities=dict(cancel={}))
            state('running', background=[
                dict(type='terminal', terminalId='task-a'),
                dict(type='terminal', terminalId='task-b')])
        elif scenario == 'cancel-action':
            state('requires_action')
            send(id='fixture-permission', method='session/request_permission', params=dict(
                sessionId='fixture-native', title='Fixture needs permission',
                options=[dict(optionId='allow', name='Allow once', kind='allow_once')]))
        else:
            state('idle', stopReason='end_turn')
    elif method == 'terminal/cancel':
        assert params['sessionId'] == 'fixture-native' and params['terminalId'] == 'task-a'
        send(id=identifier, result={})
        state('idle', stopReason='end_turn', background=[dict(type='terminal', terminalId='task-b')])
    elif method == '_session/goal':
        assert scenario.startswith('goal-lost-') and replacement
        assert params == dict(sessionId='fixture-native', action='clear')
        goal('cleared')
        send(id=identifier, result={})
    elif method == 'session/cancel':
        state('idle', stopReason='cancelled')
        state('idle', stopReason='cancelled')
";

struct RecordingSink {
    ready: blocking::Sender<()>,
    events: blocking::Sender<Event>,
    ended: Mutex<Vec<(Option<String>, String)>>,
    pins: Mutex<Vec<Option<u32>>>,
    configs: Mutex<Vec<Value>>,
    system: bool,
    managed_read_only: bool,
}

impl AgentSink for RecordingSink {
    fn set_status(&self, _: &str, status: Status, _: Option<String>) {
        if status == Status::Running {
            let _ = self.ready.send(());
        } else if status == Status::Busy {
            self.push(
                "",
                Event::Update {
                    update: json!({"fixture_busy":true}),
                },
            );
        }
    }

    fn push(&self, _: &str, event: Event) {
        let _ = self.events.send(event);
    }

    fn push_tagged(&self, sid: &str, event: Event, _: Option<String>) {
        self.push(sid, event);
    }

    fn end_turn(&self, sid: &str, id: Option<&str>, usage: Option<TurnUsage>, stop_reason: String) {
        self.ended
            .lock()
            .push((id.map(str::to_owned), stop_reason.clone()));
        self.push(sid, Event::TurnEnd { usage, stop_reason });
    }

    fn set_config_options(&self, _: &str, options: Value) {
        self.configs.lock().push(options);
    }
    fn set_agent_session_id(&self, _: &str, _: String) {}
    fn set_session_usage(&self, _: &str, _: SessionUsage) {}
    fn set_worker_background_pins(&self, _: &str, _: u32, pins: Option<u32>) {
        self.pins.lock().push(pins);
    }
    fn report_worker_tasks(&self, sid: &str, report: crate::runtime_wire::worker_task::Report) {
        self.push(
            sid,
            Event::Update {
                update: json!({"fixture_report": report}),
            },
        );
    }
    fn schedule_wakeup(&self, _: &str, _: i64, _: String) {}
    fn session_is_system(&self, _: &str) -> bool {
        self.system
    }
    fn session_is_managed_read_only(&self, _: &str) -> bool {
        self.managed_read_only
    }
    fn broadcast_error(&self, _: Option<String>, _: String) {}
    fn requeue_prompt(&self, _: &str, _: String, _: Vec<Value>, _: Option<String>) {
        panic!("unexpected automatic queue replay");
    }
}

fn fixture_spec(provider: &str, scenario: &str, managed: bool) -> LaunchSpec {
    let mut args = vec!["-I".into(), "-c".into(), ADAPTER.into(), scenario.into()];
    if managed {
        args.push("--cowboy-managed-profile=read-only-v1".into());
    }
    LaunchSpec {
        id: provider.into(),
        command: "python3".into(),
        args,
        env: HashMap::from([("COWBOY_CLAUDE_ACP_V2".into(), "1".into())]),
        remove_env: Vec::new(),
        remove_env_prefixes: Vec::new(),
        package_remove_env: BTreeSet::new(),
        package_remove_env_prefixes: BTreeSet::new(),
        acp_v2_required: false,
    }
}

#[allow(clippy::too_many_lines)] // Observe prompt and control receipts in one fixture loop.
fn drive(scenario: &str, expected: Option<&str>) -> Vec<Value> {
    let work = tempfile::tempdir().unwrap();
    let path = work.path().to_path_buf();
    let (tx, rx) = mpsc::unbounded_channel();
    let (ready_tx, ready_rx) = blocking::channel();
    let (event_tx, event_rx) = blocking::channel();
    let sink = Arc::new(RecordingSink {
        ready: ready_tx,
        events: event_tx,
        ended: Mutex::default(),
        pins: Mutex::default(),
        configs: Mutex::default(),
        system: false,
        managed_read_only: false,
    });
    let worker_sink: Arc<dyn AgentSink> = sink.clone();
    let spec = fixture_spec("codex", scenario, false);
    let initial_preferences = scenario
        .starts_with("lost-")
        .then(|| serde_json::from_value(json!({"model":"fixture"})).unwrap());
    let session = format!("sess-v2-fixture-{}", uuid::Uuid::new_v4());
    let goal_mode = scenario.starts_with("goal-lost-");
    let cmid = if goal_mode {
        format!("initial:{session}")
    } else {
        "fixture-message".into()
    };
    let worker = std::thread::spawn(move || {
        super::super::run_agent_with_initial_config(
            &spec,
            &session,
            path,
            NativeStart::New,
            false,
            initial_preferences,
            rx,
            &worker_sink,
        )
    });
    if let Some(expected) = expected {
        ready_rx.recv_timeout(Duration::from_secs(12)).unwrap();
        tx.send(AgentCommand::TurnPrompt {
            turn_id: "cowboy-turn".into(),
            command_id: "worker-prompt-command".into(),
            acknowledged_uncertain_sequence: None,
            blocks: vec![if goal_mode {
                crate::runtime_wire::delegation_goal::DelegationGoal {
                    objective: "Complete fixture".into(),
                    token_budget: None,
                }
                .initial_block("fixture".into())
            } else {
                v1::ContentBlock::Text(v1::TextContent::new("fixture"))
            }],
            cmid: Some(cmid),
        })
        .unwrap();
        let mut stop_target = None;
        let mut delivered = false;
        let mut ended = false;
        let mut busy = 0;
        loop {
            match event_rx.recv_timeout(Duration::from_secs(12)).unwrap() {
                Event::Update { update } if goal_mode && update["fixture_busy"] == true => {
                    busy += 1;
                    if busy == 2 {
                        assert!(sink.ended.lock().is_empty());
                        std::fs::write(work.path().join("resume-ready"), "").unwrap();
                    }
                }
                Event::Update { update }
                    if goal_mode && update["content"]["text"] == "fixture-disconnect" =>
                {
                    assert!(sink.ended.lock().is_empty());
                    assert_eq!(sink.pins.lock().last(), Some(&Some(1)));
                    std::fs::write(work.path().join("disconnect"), "").unwrap();
                }
                Event::PermissionRequest { .. } if scenario == "cancel-action" => {
                    tx.send(AgentCommand::Cancel).unwrap();
                }
                Event::Update { update }
                    if scenario == "cancel-terminal"
                        && stop_target.is_none()
                        && update["fixture_report"]["tasks"][0]["task_id"] == "task-a" =>
                {
                    let generation = update["fixture_report"]["tasks"][0]["assignment_generation"]
                        .as_u64()
                        .unwrap();
                    let target = crate::runtime_wire::worker_task::TerminalTarget {
                        worker_epoch: "fixture-worker".into(),
                        owner: "fixture-native".into(),
                        terminal_id: "task-a".into(),
                        assignment_generation: generation,
                    };
                    tx.send(AgentCommand::CancelAcpTerminal {
                        command_id: "expired".into(),
                        target: crate::runtime_wire::worker_task::TerminalTarget {
                            assignment_generation: generation + 1,
                            ..target.clone()
                        },
                    })
                    .unwrap();
                    stop_target = Some(target);
                }
                Event::Update { update } if update["cmid"] == "expired" => {
                    assert_eq!(update["outcome"], "not_delivered");
                    tx.send(AgentCommand::CancelAcpTerminal {
                        command_id: "valid".into(),
                        target: stop_target.as_ref().unwrap().clone(),
                    })
                    .unwrap();
                }
                Event::Update { update } if update["cmid"] == "valid" => {
                    assert_eq!(update["outcome"], "delivered");
                    delivered = true;
                    if ended {
                        break;
                    }
                }
                Event::TurnEnd { stop_reason, .. } => {
                    assert_eq!(stop_reason, expected);
                    ended = true;
                    if scenario != "cancel-terminal" || delivered {
                        break;
                    }
                }
                _ => {}
            }
        }
    }
    drop(tx);
    assert_eq!(worker.join().unwrap(), expected.is_some());
    if scenario == "sibling-pins" {
        let pins = sink.pins.lock();
        assert_eq!(pins.last(), Some(&Some(1)), "{pins:?}");
    }
    if goal_mode {
        let pins = sink.pins.lock();
        let first = pins.iter().position(|pin| *pin == Some(1)).unwrap();
        assert_eq!(pins.last(), Some(&Some(0)), "{pins:?}");
        assert!(
            !pins[first..pins.len() - 1].contains(&Some(0)),
            "lost goal pin before clear: {pins:?}"
        );
    }
    if let Some(stop) = expected {
        assert_eq!(
            &*sink.ended.lock(),
            &[(Some("cowboy-turn".into()), stop.into())]
        );
    } else {
        assert!(sink.ended.lock().is_empty());
    }
    std::fs::read_to_string(work.path().join("protocol.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect()
}

fn startup_config_fixture(
    provider: &str,
    start: NativeStart,
    supports_options: bool,
    system: bool,
    managed_read_only: bool,
    preferences: serde_json::Map<String, Value>,
) -> (Vec<Value>, Value) {
    let work = tempfile::tempdir().unwrap();
    let path = work.path().to_path_buf();
    let (tx, rx) = mpsc::unbounded_channel();
    let (ready, ready_rx) = blocking::channel();
    let (events, _event_rx) = blocking::channel();
    let sink = Arc::new(RecordingSink {
        ready,
        events,
        ended: Mutex::default(),
        pins: Mutex::default(),
        configs: Mutex::default(),
        system,
        managed_read_only,
    });
    let worker_sink: Arc<dyn AgentSink> = sink.clone();
    let spec = fixture_spec(
        provider,
        if supports_options {
            "startup-options"
        } else {
            "startup-no-options"
        },
        managed_read_only,
    );
    let session_id = format!("sess-v2-startup-{}", uuid::Uuid::new_v4());
    let worker = std::thread::spawn(move || {
        super::super::run_agent_with_initial_config(
            &spec,
            &session_id,
            path,
            start,
            false,
            Some(preferences),
            rx,
            &worker_sink,
        )
    });
    ready_rx.recv_timeout(Duration::from_secs(12)).unwrap();
    drop(tx);
    assert!(worker.join().unwrap());
    let frames = std::fs::read_to_string(work.path().join("protocol.jsonl"))
        .unwrap()
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    let options = sink.configs.lock().last().unwrap().clone();
    (frames, options)
}

#[test]
fn v2_initial_config_options_are_typed_ordered_and_unique() {
    use super::super::session_setup::v2_initial_config_options;
    let capabilities: schema::SessionCapabilities = cast(json!({"options":{}})).unwrap();
    let preferences = json!({
        "reasoning_effort":"high", "model":"preferred", "mode":"explicit-mode",
        "enabled":false, "":true, "numeric":42, "object":{"bad":true}, "null":null
    });
    let actual =
        v2_initial_config_options("claude-code", false, &capabilities, preferences.as_object());
    assert_eq!(
        json!(actual),
        json!([
            {"configId":"enabled", "type":"boolean", "value":false},
            {"configId":"mode", "type":"id", "value":"explicit-mode"},
            {"configId":"model", "type":"id", "value":"preferred"},
            {"configId":"reasoning_effort", "type":"id", "value":"high"}
        ])
    );
    assert_eq!(
        json!(v2_initial_config_options(
            "claude-code",
            false,
            &capabilities,
            None
        )),
        json!([{"configId":"mode", "type":"id", "value":"bypassPermissions"}])
    );
    assert!(
        v2_initial_config_options("claude-code", true, &capabilities, preferences.as_object())
            .is_empty()
    );
    assert!(
        v2_initial_config_options(
            "claude-code",
            false,
            &schema::SessionCapabilities::default(),
            preferences.as_object()
        )
        .is_empty()
    );
}

#[test]
fn v2_initial_config_preferences_are_applied_on_all_three_session_requests() {
    for (method, start) in [
        ("session/new", NativeStart::New),
        (
            "session/resume",
            NativeStart::Resume("fixture-native".into()),
        ),
        (
            "session/fork",
            NativeStart::Fork(crate::runtime_wire::NativeFork {
                agent_session_id: "fixture-source".into(),
                message_id: Some("fork-point".into()),
            }),
        ),
    ] {
        let preferences = json!({
            "model":"preferred", "mode":"agent-full-access",
            "reasoning_effort":"high", "enabled":true
        });
        for (capability, system, managed) in [
            (true, false, false),
            (false, false, false),
            (true, true, false),
            (true, false, true),
        ] {
            let (frames, options) = startup_config_fixture(
                "codex",
                start.clone(),
                capability,
                system,
                managed,
                preferences.as_object().unwrap().clone(),
            );
            let request = frames
                .iter()
                .find(|frame| frame["method"] == method)
                .unwrap();
            if capability && !system && !managed {
                assert_eq!(
                    request["params"]["configOptions"],
                    json!([
                        {"configId":"enabled", "type":"boolean", "value":true},
                        {"configId":"mode", "type":"id", "value":"agent-full-access"},
                        {"configId":"model", "type":"id", "value":"preferred"},
                        {"configId":"reasoning_effort", "type":"id", "value":"high"}
                    ])
                );
                for (id, value) in preferences.as_object().unwrap() {
                    let option = options
                        .as_array()
                        .unwrap()
                        .iter()
                        .find(|option| option["id"] == *id)
                        .unwrap();
                    assert_eq!(option["currentValue"], *value);
                }
                assert!(
                    !frames
                        .iter()
                        .any(|frame| frame["method"] == "session/set_config_option")
                );
            } else {
                assert!(
                    request["params"].get("configOptions").is_none(),
                    "{request}"
                );
            }
        }
    }
}

#[test]
fn v2_initial_config_default_mode_avoids_a_second_rpc_but_keeps_legacy_fallback() {
    for capability in [true, false] {
        let (frames, options) = startup_config_fixture(
            "claude-code",
            NativeStart::New,
            capability,
            false,
            false,
            serde_json::Map::new(),
        );
        let opened = frames
            .iter()
            .find(|frame| frame["method"] == "session/new")
            .unwrap();
        let sets: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "session/set_config_option")
            .collect();
        if capability {
            assert_eq!(
                opened["params"]["configOptions"],
                json!([{"configId":"mode", "type":"id", "value":"bypassPermissions"}])
            );
            assert!(sets.is_empty(), "{sets:?}");
        } else {
            assert!(opened["params"].get("configOptions").is_none());
            assert_eq!(sets.len(), 1);
            assert_eq!(sets[0]["params"]["configId"], "mode");
            assert_eq!(sets[0]["params"]["value"], "bypassPermissions");
        }
        assert!(
            options
                .as_array()
                .unwrap()
                .iter()
                .any(|option| option["id"] == "mode"
                    && option["currentValue"] == "bypassPermissions")
        );
    }
}

#[test]
fn v2_downgrade_uses_a_fresh_process_and_does_not_reuse_initialization() {
    for scenario in ["lower-version", "explicit-v1"] {
        let frames = drive(scenario, Some("EndTurn"));
        assert_eq!(frames[0]["method"], "initialize");
        assert_eq!(frames[0]["version"], 2);
        assert_eq!(frames[1]["method"], "initialize");
        assert_eq!(frames[1]["version"], 1);
        assert_ne!(frames[0]["pid"], frames[1]["pid"]);
        assert_eq!(frames[2]["method"], "session/new");
        assert!(
            frames[1..]
                .iter()
                .all(|frame| frame["pid"] == frames[1]["pid"])
        );
    }
    for scenario in ["malformed", "only-newer"] {
        let frames = drive(scenario, None);
        assert_eq!(frames.len(), 1, "{frames:?}");
        assert_eq!(frames[0]["method"], "initialize");
    }
}

#[test]
fn v2_resume_reconciles_retained_insertion_without_replaying_the_prompt() {
    for (scenario, reason) in [
        ("lost-idle", "Unknown"),
        ("lost-ack", "EndTurn"),
        ("lost-unconfirmed", "Unknown"),
    ] {
        let frames = drive(scenario, Some(reason));
        let prompts: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "session/prompt")
            .collect();
        assert_eq!(prompts.len(), 1, "{frames:?}");
        assert_eq!(
            prompts[0]["key"],
            prompt_key("worker-prompt-command").as_str()
        );
        assert_eq!(
            frames
                .iter()
                .filter(|frame| frame["method"] == "session/new")
                .count(),
            1
        );
        let resumes: Vec<_> = frames
            .iter()
            .filter(|frame| frame["method"] == "session/resume")
            .collect();
        assert_eq!(resumes.len(), 1, "{frames:?}");
        let opened = frames
            .iter()
            .find(|frame| frame["method"] == "session/new")
            .unwrap();
        assert_eq!(
            opened["params"]["configOptions"],
            json!([{"configId":"model", "type":"id", "value":"fixture"}])
        );
        assert!(
            resumes[0]["params"].get("configOptions").is_none(),
            "transport recovery must not reapply old launch preferences"
        );
        assert_eq!(
            resumes[0]["replay"]["type"] == "start",
            scenario != "lost-idle"
        );
    }
}

#[test]
fn v2_goal_resume_keeps_the_creation_command_open_across_idle_and_continuation() {
    for (scenario, stop_reason) in [
        ("goal-lost-first-idle", "Unknown"),
        ("goal-lost-gap", "EndTurn"),
        ("goal-lost-continuation", "EndTurn"),
    ] {
        let frames = drive(scenario, Some(stop_reason));
        let methods: Vec<_> = frames
            .iter()
            .map(|frame| frame["method"].as_str().unwrap())
            .collect();
        assert_eq!(
            methods
                .iter()
                .filter(|method| **method == "session/prompt")
                .count(),
            1,
            "{frames:?}"
        );
        assert_eq!(
            methods
                .iter()
                .filter(|method| **method == "session/resume")
                .count(),
            1,
            "{frames:?}"
        );
        assert_eq!(
            methods
                .iter()
                .filter(|method| **method == "_session/goal")
                .count(),
            1,
            "{frames:?}"
        );
    }
}

#[test]
fn v2_cancel_settles_once_when_foreground_requires_action() {
    let frames = drive("cancel-action", Some("Cancelled"));
    assert!(
        frames
            .iter()
            .any(|frame| frame["method"] == "session/cancel")
    );
}

#[test]
fn v2_terminal_stop_checks_assignment_and_leaves_foreground_and_sibling_running() {
    let frames = drive("cancel-terminal", Some("EndTurn"));
    let methods: Vec<_> = frames
        .iter()
        .filter(|frame| frame["method"] == "terminal/cancel" || frame["method"] == "session/cancel")
        .collect();
    assert_eq!(methods.len(), 1, "{frames:?}");
    assert_eq!(methods[0]["method"], "terminal/cancel");
    assert_eq!(methods[0]["terminal"], "task-a");
}

#[test]
fn v2_empty_background_from_one_child_leaves_the_other_pinned() {
    drive("sibling-pins", Some("EndTurn"));
}

#[test]
fn v2_cursor_updates_do_not_project_transcript_frames() {
    let mut projection = updates::Projection::default();
    let cursor = cast::<schema::SessionUpdate>(json!({
        "sessionUpdate": "cursor_update",
        "cursorId": "cursor-1",
        "anchor": {"type": "user_message", "messageId": "message-1", "position": "before"},
        "capabilities": {}
    }))
    .unwrap();
    assert!(projection.normalize("native", cursor).is_empty());
}

#[test]
fn v2_native_terminal_updates_are_valid_v1_tool_frames() {
    let mut projection = updates::Projection::default();
    let mut convert = |update| {
        let update = cast::<schema::SessionUpdate>(update).unwrap();
        let projected = projection.normalize("native", update);
        for frame in &projected {
            assert!(cast::<v1::SessionUpdate>(frame).is_ok(), "{frame}");
        }
        projected
    };
    let announced = convert(
        json!({"sessionUpdate":"terminal_update", "terminalId":"terminal-a", "command":"printf hi"}),
    );
    assert_eq!(announced[0]["sessionUpdate"], "tool_call");
    let output = convert(
        json!({"sessionUpdate":"terminal_output_chunk", "terminalId":"terminal-a", "data":"aGk="}),
    );
    assert_eq!(output[0]["_meta"]["terminal_output_delta"]["data"], "hi");
    let ended = convert(
        json!({"sessionUpdate":"terminal_update", "terminalId":"terminal-a", "exitStatus":{"exitCode":0}}),
    );
    assert_eq!(ended[0]["status"], "completed");
    assert_eq!(ended[0]["toolCallId"], announced[0]["toolCallId"]);
}

#[test]
fn v2_native_image_projection_preserves_the_output_marker_and_content() {
    let native = json!({
        "sessionUpdate": "tool_call_update",
        "toolCallId": "fixture-image",
        "status": "completed",
        "rawOutput": { "cowboyGeneratedImage": true },
        "content": [{
            "type": "content",
            "content": { "type": "image", "mimeType": "image/png", "data": "AA==" }
        }]
    });
    let mut projection = updates::Projection::default();
    let update = cast::<schema::SessionUpdate>(&native).unwrap();
    let frames = projection.normalize("native", update);
    assert_eq!(frames.len(), 1);
    let frame = &frames[0];
    assert!(cast::<v1::SessionUpdate>(frame).is_ok());
    assert_eq!(frame["status"], "completed");
    assert_eq!(frame["rawOutput"], native["rawOutput"]);
    assert_eq!(frame["content"], native["content"]);
}

fn pending() -> ForegroundRuns {
    let mut tracker = ForegroundRuns::default();
    tracker
        .start_prompt(OpenRun::prompt(
            "turn-1".into(),
            prompt_key("persisted-command"),
        ))
        .unwrap();
    tracker
}

fn complete(tracker: &mut ForegroundRuns) -> Option<schema::IdleStateUpdate> {
    tracker.open().and_then(OpenRun::take_settlement)
}

#[test]
fn requires_action_can_settle_before_the_insertion_reply() {
    let mut tracker = pending();
    tracker.observe(schema::StateUpdate::Running(
        schema::RunningStateUpdate::new(),
    ));
    tracker.observe(schema::StateUpdate::RequiresAction(
        schema::RequiresActionStateUpdate::new(),
    ));
    let idle = schema::IdleStateUpdate::new().stop_reason(schema::StopReason::Cancelled);
    tracker.observe(schema::StateUpdate::Idle(idle.clone()));
    assert!(complete(&mut tracker).is_none());
    tracker.accepted("turn-1", schema::MessageId::new("inserted-message"));
    assert_eq!(complete(&mut tracker), Some(idle.clone()));
    tracker.observe(schema::StateUpdate::Idle(idle));
    assert!(complete(&mut tracker).is_none());
}

#[test]
fn current_resume_snapshot_settles_an_open_run_and_historical_usage_does_not() {
    let mut tracker = pending();
    tracker.accepted("turn-1", schema::MessageId::new("inserted-message"));
    tracker.observe(schema::StateUpdate::Running(
        schema::RunningStateUpdate::new(),
    ));
    tracker.disconnected();
    tracker.begin_resume(Some(RetainedMessage::Exact(schema::MessageId::new(
        "inserted-message",
    ))));
    tracker.observe(schema::StateUpdate::Idle(
        schema::IdleStateUpdate::new().stop_reason(schema::StopReason::EndTurn),
    ));
    assert!(complete(&mut tracker).is_none());
    assert!(tracker.capture_replay(
        true,
        &schema::SessionUpdate::ReplayComplete(schema::ReplayComplete::new()),
    ));
    tracker.observe(schema::StateUpdate::Idle(schema::IdleStateUpdate::new()));
    assert!(tracker.finish_resume());
    assert!(complete(&mut tracker).unwrap().stop_reason.is_none());
    assert!(complete(&mut tracker).is_none());
}

#[test]
fn claude_replay_matches_the_keyed_uuid_and_its_insertion_attempt() {
    let key = schema::IdempotencyKey::new("fixture-key").unwrap();
    let sid = schema::SessionId::new("retained-native");
    let identity = RetainedMessage::for_prompt("claude-code", &sid, &key).unwrap();
    for message_id in [
        "2c29065c-d657-8fcb-9af5-3a77762d0001",
        "2c29065c-d657-8fcb-9af5-3a77762d0002",
    ] {
        assert!(identity.matches(&schema::MessageId::new(message_id)));
    }
    assert!(!identity.matches(&schema::MessageId::new(
        "2c29065c-d657-8fcb-9af5-3a77762dzzzz"
    )));
    assert!(!identity.matches(&schema::MessageId::new(
        "2a29065c-d657-8fcb-9af5-3a77762d0001"
    )));
}

#[test]
fn unsupported_version_requires_v1_in_typed_error_evidence() {
    let mismatch = |data| Error::new(-32022, "unsupported version").data(data);
    assert!(permits_v1_retry(&mismatch(
        json!({"requested": 2, "supported": [1]})
    )));
    for data in [
        json!({"requested": 2, "supported": [3]}),
        json!({"supported": [1]}),
        json!({"requested": 2, "supported": "1"}),
    ] {
        assert!(!permits_v1_retry(&mismatch(data)));
    }
    assert!(!permits_v1_retry(&Error::parse_error()));
}

#[test]
fn v2_terminal_updates_reuse_announced_tool_in_same_owner() {
    let mut projection = updates::Projection::default();
    let call = json!({"sessionUpdate":"tool_call_update","toolCallId":"call","title":"printf hi","kind":"execute"});
    projection.normalize("owner", cast(call).unwrap());
    let terminal =
        json!({"sessionUpdate":"terminal_output_chunk","terminalId":"call","data":"aGk="});
    let frames = projection.normalize("owner", cast(&terminal).unwrap());
    assert_eq!(frames.len(), 1);
    assert_eq!(frames[0]["toolCallId"], "call");
    assert_eq!(frames[0]["_meta"]["terminal_output_delta"]["data"], "hi");
    let other = projection.normalize("other-owner", cast(terminal).unwrap());
    assert_eq!(other[0]["toolCallId"], "acp-terminal:call");
}

#[test]
fn v2_terminal_reference_redirects_after_early_terminal_announcement() {
    let mut projection = updates::Projection::default();
    let terminal = json!({"sessionUpdate":"terminal_update","terminalId":"terminal"});
    let early = projection.normalize("owner", cast(terminal).unwrap());
    assert_eq!(early[0]["toolCallId"], "acp-terminal:terminal");
    let call = json!({"sessionUpdate":"tool_call_update","toolCallId":"call","title":"printf hi",
        "content":[{"type":"terminal","terminalId":"terminal"}]});
    let announced = projection.normalize("owner", cast(call).unwrap());
    assert_eq!(announced[0]["sessionUpdate"], "tool_call");
    let exit = json!({"sessionUpdate":"terminal_update","terminalId":"terminal","exitStatus":{"exitCode":0}});
    let finished = projection.normalize("owner", cast(exit).unwrap());
    assert_eq!(finished.len(), 1);
    assert_eq!(finished[0]["toolCallId"], "call");
    assert!(finished[0].get("status").is_none());
    assert_eq!(finished[0]["_meta"]["terminal_exit"]["exit_code"], 0);
    assert!(cast::<v1::SessionUpdate>(&finished[0]).is_ok());
}

#[test]
fn offer_table_is_unchanged_for_present_providers() {
    for managed in [false, true] {
        let sink: Arc<dyn AgentSink> = Arc::new(RecordingSink {
            ready: blocking::channel().0,
            events: blocking::channel().0,
            ended: Mutex::default(),
            pins: Mutex::default(),
            configs: Mutex::default(),
            system: false,
            managed_read_only: managed,
        });
        for profile in [false, true] {
            let spec = fixture_spec("codex", "", profile);
            assert_eq!(offer_for(&spec, &sink, "s"), !managed || profile);
        }
        for flag in [None, Some("0"), Some("1")] {
            let mut spec = fixture_spec("claude-code", "", false);
            spec.env.clear();
            if let Some(value) = flag {
                spec.env.insert("COWBOY_CLAUDE_ACP_V2".into(), value.into());
            }
            assert_eq!(offer_for(&spec, &sink, "s"), flag == Some("1"));
        }
        for id in [
            "claude-deepseek",
            "codex-deepseek",
            "matrix-pi-openai",
            "matrix-pi-anthropic",
            "matrix-pi-gemini",
            "matrix-pi-deepseek",
            "deepseek-harness",
            "antigravity",
            "grok",
        ] {
            assert!(!offer_for(&fixture_spec(id, "", false), &sink, "s"), "{id}");
        }
    }
}

#[test]
fn required_v2_fails_on_a_v1_answer_and_on_a_v1_only_error() {
    for scenario in ["lower-version", "explicit-v1"] {
        let work = tempfile::tempdir().unwrap();
        let mut spec = fixture_spec("test-cloud", scenario, false);
        spec.acp_v2_required = true;
        let sink: Arc<dyn AgentSink> = Arc::new(RecordingSink {
            ready: blocking::channel().0,
            events: blocking::channel().0,
            ended: Mutex::default(),
            pins: Mutex::default(),
            configs: Mutex::default(),
            system: false,
            managed_read_only: false,
        });
        assert!(offer_for(&spec, &sink, "s"));
        let (tx, rx) = mpsc::unbounded_channel();
        drop(tx);
        assert!(!crate::acp::run_agent_with_sink(
            &spec,
            "s",
            work.path().to_owned(),
            NativeStart::New,
            false,
            rx,
            &sink
        ));
        let log = std::fs::read_to_string(work.path().join("protocol.jsonl")).unwrap();
        assert_eq!(log.lines().count(), 1, "{log}");
        assert_eq!(serde_json::from_str::<Value>(&log).unwrap()["version"], 2);
    }
}

#[path = "tests/cloud.rs"]
mod cloud;
