use super::*;
use machine_wire::FromPeer;
use serde_json::json;

fn line(machine: &str) -> Line {
    Line {
        machine: machine.into(),
        generation: 1,
    }
}
fn intent() -> PreparationV1 {
    PreparationV1 {
        schema: 1,
        phase: "preparing".into(),
        runtime: RuntimeLocation {
            machine_id: "worker".into(),
            cwd: "/runtime".into(),
        },
        machine_id: "code".into(),
        workspace_id: "project".into(),
        source_path: "/source".into(),
        executor_digest: format!("sha256:{}", "a".repeat(64)),
    }
}
fn binding() -> BindingV1 {
    let i = intent();
    BindingV1 {
        schema: 1,
        id: "binding".into(),
        revision: 1,
        runtime: i.runtime,
        environment: EnvironmentLocation {
            machine_id: i.machine_id,
            id: "env".into(),
            incarnation: "inc".into(),
            executor_digest: i.executor_digest,
            protocol: 1,
        },
        workspace: WorkspaceLocation {
            id: i.workspace_id,
            worktree_id: "n-test".into(),
            source_path: i.source_path,
            cwd: "/work".into(),
        },
        access: ExecutionAccess::Project,
    }
}
fn request() -> RuntimeRequest {
    RuntimeRequest {
        session_id: "n-test".into(),
        worker_epoch: "current".into(),
        request_id: "r".into(),
        binding: binding(),
        command: Command::Invoke {
            invocation: p::Invocation {
                operation_id: "op".into(),
                method: "shell/run".into(),
                params: json!({"input":["abc",45]}),
            },
            wait_ms: 20,
        },
    }
}
fn result(outcome: p::Outcome) -> Response {
    Response::Call {
        response: p::Response::Operation { outcome },
    }
}
fn event(id: &str, response: Response) -> Event {
    Event::ExecutionResponse {
        request_id: id.into(),
        response: Box::new(response),
    }
}

struct Pair {
    code: Option<Line>,
    sent: Vec<(String, Action)>,
    replies: Vec<RuntimeReply>,
    effects: usize,
    cut_before: bool,
}
impl Lines for Pair {
    fn current(&self, machine: &str) -> Option<Line> {
        match machine {
            "worker" | "other" => Some(line(machine)),
            "code" => self.code.clone(),
            _ => None,
        }
    }
    fn send(&mut self, to: &Line, frame: Frame) -> bool {
        assert!(self.current(&to.machine).as_ref() == Some(to));
        let text = frame.encode().unwrap();
        match Frame::decode(FromPeer::Controller, &text).unwrap() {
            Frame::Command {
                command:
                    Control::Execution {
                        request_id,
                        request,
                    },
            } => {
                assert_eq!(to.machine, "code");
                assert_eq!(request.machine_id, "code");
                if self.cut_before {
                    return false;
                }
                if let Action::Call {
                    command: Command::Invoke { .. },
                    ..
                } = &request.action
                {
                    self.effects += 1;
                }
                self.sent.push((request_id, request.action));
            }
            Frame::Runtime {
                frame: Runtime::ExecutionReply { reply },
            } => self.replies.push(*reply),
            _ => panic!("wrong direction"),
        }
        true
    }
}
impl Pair {
    fn new() -> Self {
        Self {
            code: Some(line("code")),
            sent: vec![],
            replies: vec![],
            effects: 0,
            cut_before: false,
        }
    }
    fn last(&self) -> String {
        self.sent.last().unwrap().0.clone()
    }
    fn complete(&mut self, r: &mut Relay, response: Response) {
        assert!(
            r.response(self, &line("code"), event(&self.last(), response))
                .unwrap()
        );
    }
}
fn prepare(db: Journal, pair: &mut Pair, provider: ProviderKind) -> Result<Relay> {
    Relay::prepare(
        db,
        "service".into(),
        "n-test".into(),
        provider,
        intent(),
        pair,
    )
}
fn database(dir: &tempfile::TempDir) -> Journal {
    Journal::create(&dir.path().join("db"), &dir.path().join("witness")).unwrap()
}
fn running(dir: &tempfile::TempDir) -> (Relay, Pair) {
    let mut pair = Pair::new();
    let mut r = prepare(database(dir), &mut pair, ProviderKind::Codex).unwrap();
    pair.complete(
        &mut r,
        Response::Prepared {
            binding: Box::new(binding()),
        },
    );
    r.activate(&pair, line("worker"), "current".into()).unwrap();
    (r, pair)
}

#[test]
fn preparation_matches_before_start() {
    let dir = tempfile::tempdir().unwrap();
    let mut pair = Pair::new();
    let db = database(&dir);
    assert!(prepare(db.clone(), &mut pair, ProviderKind::Grok).is_err());
    #[cfg(not(feature = "claude-open"))]
    assert!(prepare(db.clone(), &mut pair, ProviderKind::Claude).is_err());
    assert!(pair.sent.is_empty());
    let mut r = prepare(db.clone(), &mut pair, ProviderKind::Codex).unwrap();
    assert!(r.for_start().is_none());
    assert!(matches!(pair.sent[0].1, Action::Prepare { .. }));
    assert_eq!(
        Relay::after_restart(&db, "n-test").unwrap(),
        Some(State::Held(Reason::Interrupted))
    );
    let mut b = binding();
    b.environment.executor_digest = format!("sha256:{}", "b".repeat(64));
    pair.complete(
        &mut r,
        Response::Prepared {
            binding: Box::new(b),
        },
    );
    assert_eq!(r.state(), State::Held(Reason::InvalidBinding));
    assert!(r.for_start().is_none());
}

#[test]
fn owner_and_epoch_fence() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    let mut other = request();
    other.session_id = "n-foreign".into();
    let mut old = request();
    old.worker_epoch = "old".into();
    let mut foreign = request();
    foreign.binding.workspace.cwd = "/other".into();
    for req in [other, old, foreign] {
        r.request(&mut pair, &line("worker"), req).unwrap();
    }
    r.request(&mut pair, &line("other"), request()).unwrap();
    let mut stale = line("worker");
    stale.generation = 0;
    r.request(&mut pair, &stale, request()).unwrap();
    assert_eq!(pair.effects, 0);
    assert_eq!(pair.replies.len(), 4);
    assert!(pair.replies.iter().all(|r| r.response
        == Response::Refused {
            reason: Refusal::IdentityMismatch
        }));
}

#[test]
fn lost_reply_repeats_only_observe() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    r.request(&mut pair, &line("worker"), request()).unwrap();
    let first = pair.last();
    let mut retry = request();
    retry.request_id = "retry".into();
    r.request(&mut pair, &line("worker"), retry).unwrap();
    assert_eq!(pair.effects, 1);
    assert!(
        matches!(&pair.sent.last().unwrap().1,Action::Call{command:Command::Observe{operation_id,..},..} if operation_id=="op")
    );
    let answer = result(p::Outcome::Completed {
        reply: json!({"opaque":[3,"a"]}),
    });
    pair.complete(&mut r, answer.clone());
    assert_eq!(pair.replies[0].request_id, "retry");
    assert!(pair.replies[0].response == answer);
    r.response(&mut pair, &line("code"), event(&first, answer))
        .unwrap();
    let mut changed = request();
    if let Command::Invoke { invocation, .. } = &mut changed.command {
        invocation.params = json!({"input":"different"});
    }
    r.request(&mut pair, &line("worker"), changed).unwrap();
    assert!(matches!(
        pair.replies.last().unwrap().response,
        Response::Refused { .. }
    ));
    assert_eq!(pair.sent.len(), 3);
    drop(r);
    let db = Journal::open(&dir.path().join("db"), &dir.path().join("witness")).unwrap();
    assert_eq!(
        Relay::after_restart(&db, "n-test").unwrap(),
        Some(State::Held(Reason::UnknownCall))
    );
    assert!(prepare(db, &mut pair, ProviderKind::Codex).is_err());
    assert_eq!(pair.effects, 1);
}

#[test]
fn cut_before_and_after_effect() {
    for before in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut r, mut pair) = running(&dir);
        pair.cut_before = before;
        r.request(&mut pair, &line("worker"), request()).unwrap();
        pair.code = None;
        r.tick(&mut pair, Instant::now()).unwrap();
        assert_eq!(r.state(), State::Held(Reason::CodeOffline));
        assert!(pair.replies[0].response == result(p::Outcome::Unknown));
        pair.code = Some(Line {
            generation: 2,
            ..line("code")
        });
        r.request(&mut pair, &line("worker"), request()).unwrap();
        assert_eq!(pair.effects, usize::from(!before));
        assert_eq!(pair.replies.len(), 2);
    }
}

#[test]
fn offline_never_runs_here() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    pair.code = None;
    r.request(&mut pair, &line("worker"), request()).unwrap();
    assert_eq!(pair.sent.len(), 1);
    assert_eq!(pair.effects, 0);
    assert!(matches!(
        pair.replies[0].response,
        Response::Refused {
            reason: Refusal::Unavailable
        }
    ));
    assert_eq!(
        Relay::after_restart(&r.db, "n-test").unwrap(),
        Some(State::Held(Reason::CodeOffline))
    );
}

#[test]
fn close_requires_current_confirmation() {
    for confirm in [true, false] {
        let dir = tempfile::tempdir().unwrap();
        let (mut r, mut pair) = running(&dir);
        r.close(&mut pair).unwrap();
        let id = pair.last();
        assert!(
            !r.response(&mut pair, &line("other"), event(&id, Response::Closed))
                .unwrap()
        );
        assert!(
            !r.response(&mut pair, &line("code"), event("foreign", Response::Closed))
                .unwrap()
        );
        assert_eq!(r.state(), State::Closing);
        if confirm {
            pair.complete(&mut r, Response::Closed);
            assert_eq!(r.state(), State::Closed);
        } else {
            r.tick(&mut pair, Instant::now() + DEADLINE).unwrap();
            assert_eq!(r.state(), State::Held(Reason::UnconfirmedClose));
            assert!(
                !r.response(&mut pair, &line("code"), event(&id, Response::Closed))
                    .unwrap()
            );
        }
    }
}

#[test]
fn same_transport_retry_and_missing_result() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    r.request(&mut pair, &line("worker"), request()).unwrap();
    let id = pair.last();
    // A replay of the worker repeats the request at once. A lookup could
    // overtake the command on its way and find nothing.
    r.request(&mut pair, &line("worker"), request()).unwrap();
    assert_eq!(pair.last(), id);
    assert!(pair.replies.is_empty());
    for slot in r.pending.values_mut() {
        slot.since -= Duration::from_secs(30);
    }
    r.tick(&mut pair, Instant::now()).unwrap();
    r.request(&mut pair, &line("worker"), request()).unwrap();
    assert_ne!(pair.last(), id);
    assert_eq!(pair.effects, 1);
    assert!(
        !r.response(
            &mut pair,
            &line("code"),
            event(&id, result(p::Outcome::Pending))
        )
        .unwrap()
    );
    pair.complete(&mut r, result(p::Outcome::Missing));
    assert!(pair.replies[0].response == result(p::Outcome::Unknown));
    assert_eq!(r.state(), State::Held(Reason::UnknownCall));
}

#[test]
fn a_repeat_after_the_answer_leaves_other_calls_alone() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    r.request(&mut pair, &line("worker"), request()).unwrap();
    let done = result(p::Outcome::Completed { reply: json!({}) });
    pair.complete(&mut r, done);
    let mut other = request();
    other.request_id = "other".into();
    if let Command::Invoke { invocation, .. } = &mut other.command {
        invocation.operation_id = "other".into();
    }
    r.request(&mut pair, &line("worker"), other).unwrap();
    // The worker sent this before it had the answer.
    r.request(&mut pair, &line("worker"), request()).unwrap();
    pair.complete(&mut r, result(p::Outcome::Missing));
    assert!(pair.replies[1].response == result(p::Outcome::Unknown));
    assert_eq!(r.state(), State::Running);
    assert_eq!(r.pending.len(), 1);
    assert_eq!(pair.replies.len(), 2);
}

#[test]
fn unsupported_request_receives_a_refusal() {
    let text = Frame::Runtime {
        frame: Runtime::ExecutionRequest {
            request: Box::new(request()),
        },
    }
    .encode()
    .unwrap();
    assert!(Frame::decode(FromPeer::Machine, &text).is_ok());
    let unsupported = text.replace("\"invoke\"", "\"new_command\"");
    assert!(Frame::decode(FromPeer::Machine, &unsupported).is_err());
    assert!(
        matches!(Frame::refusal(&unsupported),Some(Frame::Runtime{frame:Runtime::ExecutionReply{reply}}) if reply.request_id=="r" && matches!(reply.response,Response::Refused{reason:Refusal::InvalidRequest}))
    );
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    for command in [
        Command::Shutdown,
        Command::Events {
            after: 0,
            wait_ms: p::MAX_WAIT_MS + 1,
        },
        Command::Observe {
            operation_id: "foreign".into(),
            wait_ms: 0,
        },
    ] {
        r.request(
            &mut pair,
            &line("worker"),
            RuntimeRequest {
                command,
                ..request()
            },
        )
        .unwrap();
    }
    assert_eq!(pair.sent.len(), 1);
    assert_eq!(pair.replies.len(), 3);
}

use machine_link::Execution;
use machine_wire::StartSession;

fn network(db: Journal) -> Network {
    let i = intent();
    Network::new(
        db,
        Target {
            service: "service".into(),
            worker: i.runtime.machine_id,
            code: i.machine_id,
            workspace: i.workspace_id,
            source_path: i.source_path,
            executor_digest: i.executor_digest,
            worker_service: None,
        },
        Default::default(),
    )
    .unwrap()
}

fn launch() -> StartSession {
    StartSession {
        session_id: "n-test".into(),
        provider: "fixture".into(),
        provider_version: "v".into(),
        generation: "build".into(),
        provider_generation_digest: "digest".into(),
        cwd: "/local".into(),
        ..Default::default()
    }
}

fn drain(n: &Network, m: &str) -> Vec<Frame> {
    let mut frames = vec![];
    n.flush(&line(m), &mut |raw| {
        frames.push(Frame::decode(FromPeer::Controller, raw).unwrap());
        Ok(())
    })
    .unwrap();
    frames
}

fn reply_to(n: &Network, m: &str, response: Response) -> Action {
    let mut frames = drain(n, m);
    assert_eq!(frames.len(), 1);
    let Frame::Command {
        command: Control::Execution {
            request_id,
            request,
        },
    } = frames.pop().unwrap()
    else {
        panic!()
    };
    assert_eq!(request.machine_id, m);
    n.accept(
        &line(m),
        Frame::Event {
            event: event(&request_id, response),
        },
    )
    .unwrap();
    request.action
}

fn online_pair(
    root: &tempfile::TempDir,
) -> (Network, machine_link::View, std::sync::mpsc::Receiver<()>) {
    let db = database(root);
    let n = network(db.clone());
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    n.online(line("worker"), tx.clone()).unwrap();
    n.online(line("code"), tx).unwrap();
    let mut launch = launch();
    assert!(n.place("worker", &mut launch).is_err());
    assert!(launch.execution_binding.is_none());
    assert!(reserved(&db, "n-test").unwrap());
    assert!(matches!(
        reply_to(
            &n,
            "worker",
            Response::RuntimePrepared {
                runtime: intent().runtime
            }
        ),
        Action::PrepareRuntime { .. }
    ));
    assert!(n.place("worker", &mut launch).is_err());
    assert!(matches!(
        reply_to(
            &n,
            "code",
            Response::Prepared {
                binding: Box::new(binding())
            }
        ),
        Action::Prepare { .. }
    ));
    n.place("worker", &mut launch).unwrap();
    assert_eq!(launch.cwd, "/runtime");
    assert_eq!(launch.split_binding(), Some(&binding()));
    assert!(n.allowed("n-test", true));
    assert!(!n.allowed("n-test", false));
    let view = machine_link::View::new(machine_link::Session {
        account: "fixture".into(),
        epoch: 1,
        worker: Some("current".into()),
        launch,
    })
    .unwrap();
    n.worker(&line("worker"), &view).unwrap();
    assert!(n.allowed("n-test", false));
    (n, view, _rx)
}

#[test]
fn end_does_not_wait_for_an_event_poll() {
    let root = tempfile::tempdir().unwrap();
    let (n, mut view, _rx) = online_pair(&root);
    let request = RuntimeRequest {
        command: Command::Events {
            after: 0,
            wait_ms: 100,
        },
        ..request()
    };
    n.accept(
        &line("worker"),
        Frame::Runtime {
            frame: Runtime::ExecutionRequest {
                request: Box::new(request),
            },
        },
    )
    .unwrap();
    view.exited = true;
    n.worker(&line("worker"), &view).unwrap();
    assert!(drain(&n, "code").is_empty());
    assert_eq!(n.state("n-test").unwrap(), Some(State::Dormant));
}

#[test]
fn placement_and_cut_at_writer() {
    let root = tempfile::tempdir().unwrap();
    let (n, _view, _rx) = online_pair(&root);
    n.accept(
        &line("worker"),
        Frame::Runtime {
            frame: Runtime::ExecutionRequest {
                request: Box::new(request()),
            },
        },
    )
    .unwrap();
    let mut writes = 0;
    n.first_byte("n-test", false, &mut || writes += 1).unwrap();
    n.offline(&line("worker"));
    assert!(n.first_byte("n-test", false, &mut || writes += 1).is_err());
    assert_eq!(writes, 1);
    assert!(drain(&n, "code").is_empty());
    assert!(!n.allowed("n-test", false));
    assert_eq!(
        n.state("n-test").unwrap(),
        Some(State::Held(Reason::UnknownCall))
    );
}

#[test]
fn every_line_that_comes_or_goes_counts() {
    let root = tempfile::tempdir().unwrap();
    let n = network(database(&root));
    let (wake, _woken) = std::sync::mpsc::sync_channel(1);
    let lines = || (n.changes(), n.both_online("n-test"));
    let mut before = lines();
    assert!(!before.1);
    let mut moved = |both: bool, change: &dyn Fn()| {
        change();
        let now = lines();
        assert!(now.0 > before.0 && now.1 == both, "{before:?} {now:?}");
        before = now;
    };
    moved(false, &|| n.online(line("worker"), wake.clone()).unwrap());
    moved(true, &|| n.online(line("code"), wake.clone()).unwrap());
    for machine in ["code", "worker"] {
        moved(false, &|| n.offline(&line(machine)));
        moved(true, &|| n.online(line(machine), wake.clone()).unwrap());
    }
}

#[test]
fn offline_route_cannot_fall_back_after_restart() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = network(db.clone());
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    n.online(line("worker"), tx.clone()).unwrap();
    assert!(n.place("worker", &mut launch()).is_err());
    assert!(drain(&n, "worker").is_empty());
    drop(n);
    let next = network(db);
    next.online(line("worker"), tx.clone()).unwrap();
    next.online(line("code"), tx).unwrap();
    assert!(next.place("worker", &mut launch()).is_err());
    assert_eq!(next.state("n-test").unwrap(), Some(State::Preparing));
    assert!(matches!(
        reply_to(
            &next,
            "worker",
            Response::RuntimePrepared {
                runtime: intent().runtime
            }
        ),
        Action::PrepareRuntime { .. }
    ));
}

#[test]
fn describe_before_activation_is_retryable() {
    for pinned in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let mut pair = Pair::new();
        let mut r = prepare(database(&dir), &mut pair, ProviderKind::Codex).unwrap();
        if pinned {
            r.worker = Some((line("worker"), String::new()));
        }
        pair.complete(
            &mut r,
            Response::Prepared {
                binding: Box::new(binding()),
            },
        );
        let describe = RuntimeRequest {
            command: Command::Describe,
            ..request()
        };
        r.request(&mut pair, &line("worker"), describe.clone())
            .unwrap();
        assert!(matches!(
            pair.replies[0].response,
            Response::Refused {
                reason: Refusal::Unavailable
            }
        ));
        assert_eq!(r.state(), State::Prepared);
        let mut foreign = describe.clone();
        foreign.session_id = "n-elsewhere".into();
        r.request(&mut pair, &line("worker"), foreign).unwrap();
        r.request(&mut pair, &line("other"), describe.clone())
            .unwrap();
        assert!(pair.replies[1..].iter().all(|r| matches!(
            r.response,
            Response::Refused {
                reason: Refusal::IdentityMismatch
            }
        )));
        assert_eq!(pair.sent.len(), 1);
        r.activate(&pair, line("worker"), "current".into()).unwrap();
        r.request(&mut pair, &line("worker"), describe).unwrap();
        assert!(matches!(
            pair.sent[1].1,
            Action::Call {
                command: Command::Describe,
                ..
            }
        ));
    }
}

#[test]
fn checkout_has_six_minutes_but_calls_have_one() {
    for seconds in [359, 360] {
        let dir = tempfile::tempdir().unwrap();
        let mut pair = Pair::new();
        let mut r = prepare(database(&dir), &mut pair, ProviderKind::Codex).unwrap();
        let since = r.pending.values().next().unwrap().since;
        r.tick(&mut pair, since + Duration::from_secs(seconds))
            .unwrap();
        if seconds == 360 {
            assert_eq!(r.state(), State::Held(Reason::Interrupted));
        } else {
            assert_eq!(r.state(), State::Preparing);
            pair.complete(
                &mut r,
                Response::Prepared {
                    binding: Box::new(binding()),
                },
            );
            r.activate(&pair, line("worker"), "current".into()).unwrap();
            r.request(&mut pair, &line("worker"), request()).unwrap();
            let start = r.pending.values().next().unwrap().since;
            r.tick(&mut pair, start + Duration::from_secs(60)).unwrap();
            assert_eq!(r.state(), State::Held(Reason::UnknownCall));
        }
    }
}

fn proof(n: &Network, generation: u64, scope: Scope) {
    let code = Line {
        generation,
        ..line("code")
    };
    let mut frames = vec![];
    n.flush(&code, &mut |text| {
        frames.push(Frame::decode(FromPeer::Controller, text).unwrap());
        Ok(())
    })
    .unwrap();
    assert_eq!(frames.len(), 1, "expected one binding check");
    let Frame::Command {
        command: Control::Execution {
            request_id,
            request,
        },
    } = frames.pop().unwrap()
    else {
        panic!()
    };
    assert!(
        matches!(request.action,Action::Call{command:Command::Describe,binding:b,..} if *b==binding())
    );
    n.accept(
        &code,
        Frame::Event {
            event: event(
                &request_id,
                Response::Call {
                    response: p::Response::Ready {
                        scope,
                        initialization: json!({}),
                        event_cursor: 0,
                    },
                },
            ),
        },
    )
    .unwrap();
}
fn reopen(root: &tempfile::TempDir) -> (Network, std::sync::mpsc::Receiver<()>) {
    let n = network(Journal::open(&root.path().join("db"), &root.path().join("witness")).unwrap());
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    for m in ["code", "worker"] {
        n.online(line(m), tx.clone()).unwrap();
    }
    (n, rx)
}
fn resume(restart: bool) {
    let dir = tempfile::tempdir().unwrap();
    let (mut n, mut v, mut _rx) = online_pair(&dir);
    v.exited = true;
    n.worker(&line("worker"), &v).unwrap();
    assert!(
        drain(&n, "code").is_empty(),
        "worker exit must preserve workspace"
    );
    if restart {
        drop(n);
        (n, _rx) = reopen(&dir);
    }
    let mut next = launch();
    assert!(n.place("worker", &mut next).is_err());
    proof(&n, 1, Scope::from_binding(&binding()));
    n.place("worker", &mut next).unwrap();
    assert_eq!(next.split_binding(), Some(&binding()));
    v.exited = false;
    v.binding.epoch += 1;
    v.binding.worker = Some("next".into());
    n.worker(&line("worker"), &v).unwrap();
    assert!(n.allowed("n-test", false));
    n.worker(&line("worker"), &v).unwrap();
}
#[test]
fn resume_after_exit() {
    resume(false)
}
#[test]
fn resume_after_restart() {
    resume(true)
}
#[test]
fn code_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let (n, _v, _rx) = online_pair(&dir);
    n.offline(&line("code"));
    let (tx, _r) = std::sync::mpsc::sync_channel(1);
    n.online(
        Line {
            generation: 2,
            ..line("code")
        },
        tx,
    )
    .unwrap();
    assert!(!n.allowed("n-test", false));
    proof(&n, 2, Scope::from_binding(&binding()));
    assert!(n.allowed("n-test", false));
}
#[test]
fn worker_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let (n, v, _rx) = online_pair(&dir);
    n.offline(&line("worker"));
    let (tx, _r) = std::sync::mpsc::sync_channel(1);
    let worker = Line {
        generation: 2,
        ..line("worker")
    };
    n.online(worker.clone(), tx).unwrap();
    assert!(drain(&n, "code").is_empty());
    n.worker(&worker, &v).unwrap();
    assert!(!n.allowed("n-test", false));
    proof(&n, 1, Scope::from_binding(&binding()));
    assert!(n.allowed("n-test", false));
}
#[test]
fn service_restart_live() {
    let dir = tempfile::tempdir().unwrap();
    let (n, v, _rx) = online_pair(&dir);
    drop(n);
    let (n, _rx) = reopen(&dir);
    n.worker(&line("worker"), &v).unwrap();
    assert!(!n.allowed("n-test", false));
    proof(&n, 1, Scope::from_binding(&binding()));
    assert!(n.allowed("n-test", false));
}
#[test]
fn sixty_fifth_session() {
    let dir = tempfile::tempdir().unwrap();
    let (n, mut v, _rx) = online_pair(&dir);
    for i in 0..65 {
        v.exited = true;
        n.worker(&line("worker"), &v).unwrap();
        if n.state(&v.binding.launch.session_id).unwrap() == Some(State::Closing) {
            reply_to(&n, "code", Response::Closed);
        }
        let mut start = launch();
        start.session_id = format!("n-{i}");
        assert_ne!(
            n.place("worker", &mut start),
            Err(machine_link::Error::Limit)
        );
        reply_to(
            &n,
            "worker",
            Response::RuntimePrepared {
                runtime: intent().runtime,
            },
        );
        let mut b = binding();
        b.workspace.worktree_id = start.session_id.clone();
        reply_to(
            &n,
            "code",
            Response::Prepared {
                binding: Box::new(b),
            },
        );
        n.place("worker", &mut start).unwrap();
        v.binding.launch = start;
        v.exited = false;
        n.worker(&line("worker"), &v).unwrap();
    }
}
#[test]
fn full_table_visible() {
    let dir = tempfile::tempdir().unwrap();
    let (n, _, _rx) = online_pair(&dir);
    for i in 0..64 {
        let mut l = launch();
        l.session_id = format!("n-{i}");
        let result = n.place("worker", &mut l);
        if i == 63 {
            assert_eq!(result, Err(machine_link::Error::Limit));
            assert!(matches!(
                n.state(&l.session_id).unwrap(),
                Some(State::Held(_))
            ));
        } else {
            assert_eq!(drain(&n, "worker").len(), 1);
        }
    }
}

#[test]
fn crash_with_unconfirmed_call_requires_specific_review() {
    let dir = tempfile::tempdir().unwrap();
    let (n, v, _rx) = online_pair(&dir);
    let invoke = || Frame::Runtime {
        frame: Runtime::ExecutionRequest {
            request: Box::new(request()),
        },
    };
    n.accept(&line("worker"), invoke()).unwrap();
    assert_eq!(drain(&n, "code").len(), 1);
    drop(n);
    let (n, _rx) = reopen(&dir);
    n.worker(&line("worker"), &v).unwrap();
    assert!(drain(&n, "code").is_empty());
    assert_eq!(
        n.state("n-test").unwrap(),
        Some(State::Held(Reason::UnknownCall))
    );
    let ticket = n.ticket("n-test").unwrap().unwrap();
    assert!(n.acknowledge("n-test", "wrong", |_| Ok(())).is_err());
    assert!(
        n.acknowledge("n-test", &ticket, |_| anyhow::bail!("cut"))
            .is_err()
    );
    assert!(!n.allowed("n-test", false));
    n.acknowledge("n-test", &ticket, |_| Ok(())).unwrap();
    assert!(n.acknowledge("n-test", &ticket, |_| Ok(())).is_err());
    proof(&n, 1, Scope::from_binding(&binding()));
    n.accept(&line("worker"), invoke()).unwrap();
    assert!(matches!(
        reply_to(
            &n,
            "code",
            result(p::Outcome::Completed { reply: json!(null) })
        ),
        Action::Call {
            command: Command::Observe { .. },
            ..
        }
    ));
}

#[test]
fn recovery_rejects_unproven_owners() {
    for mismatch in 0..3 {
        let dir = tempfile::tempdir().unwrap();
        let (n, mut v, _rx) = online_pair(&dir);
        drop(n);
        let (n, _rx) = reopen(&dir);
        match mismatch {
            0 => v.binding.worker = Some("stale".into()),
            1 => {
                let Some(machine_wire::execution::LaunchBinding::Split(b)) =
                    v.binding.launch.execution_binding.as_deref_mut()
                else {
                    unreachable!()
                };
                b.workspace.cwd = "/other".into();
            }
            _ => {}
        }
        let answer = n.worker(&line("worker"), &v);
        if mismatch < 2 {
            assert!(answer.is_err());
            assert!(drain(&n, "code").is_empty());
        } else {
            answer.unwrap();
            let mut scope = Scope::from_binding(&binding());
            scope.incarnation = "another".into();
            proof(&n, 1, scope);
        }
        assert!(!n.allowed("n-test", false));
        assert!(matches!(n.state("n-test").unwrap(), Some(State::Held(_))));
    }
}

#[test]
fn completed_call_survives_worker_first_reconnect() {
    let dir = tempfile::tempdir().unwrap();
    let (n, v, _rx) = online_pair(&dir);
    n.accept(
        &line("worker"),
        Frame::Runtime {
            frame: Runtime::ExecutionRequest {
                request: Box::new(request()),
            },
        },
    )
    .unwrap();
    reply_to(
        &n,
        "code",
        result(p::Outcome::Completed { reply: json!(null) }),
    );
    drop(n);
    let n = network(Journal::open(&dir.path().join("db"), &dir.path().join("witness")).unwrap());
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    n.online(line("worker"), tx.clone()).unwrap();
    n.worker(&line("worker"), &v).unwrap();
    assert!(!n.allowed("n-test", false));
    n.online(line("code"), tx).unwrap();
    proof(&n, 1, Scope::from_binding(&binding()));
    assert!(n.allowed("n-test", false));
}

#[test]
fn late_terminal_commit_allows_a_new_start() {
    let dir = tempfile::tempdir().unwrap();
    let (n, mut v, _rx) = online_pair(&dir);
    v.unreachable = true;
    n.worker(&line("worker"), &v).unwrap();
    v.exited = true;
    v.unreachable = false;
    n.ended(&v).unwrap();
    assert_eq!(n.state("n-test").unwrap(), Some(State::Dormant));
    assert!(n.place("worker", &mut launch()).is_err());
    n.ended(&v).unwrap();
    proof(&n, 1, Scope::from_binding(&binding()));
    n.ended(&v).unwrap();
    n.place("worker", &mut launch()).unwrap();
}

#[test]
fn recovery_wire_carries_the_original_workspace() {
    let frame = json!({"type":"command","command":{"command":"execution","request_id":"r",
        "request":{"service_id":"svc","machine_id":"code","action":{"kind":"recover",
        "session_id":"n-test","intent":{"schema":1,"phase":"recovering","operation_id":"attempt",
        "previous":binding()}}}}});
    let raw = frame.to_string();
    let decoded = Frame::decode(FromPeer::Controller, &raw).unwrap();
    assert_eq!(serde_json::to_value(decoded).unwrap(), frame);
}

#[test]
fn lost_workspace_has_a_distinct_person_action() {
    let dir = tempfile::tempdir().unwrap();
    let (n, mut v, _rx) = online_pair(&dir);
    v.exited = true;
    n.worker(&line("worker"), &v).unwrap();
    assert!(n.place("worker", &mut launch()).is_err());
    reply_to(
        &n,
        "code",
        Response::Refused {
            reason: Refusal::EnvironmentLost,
        },
    );
    assert_ne!(n.state("n-test").unwrap(), Some(State::Held(Reason::Proof)));
    assert!(!n.allowed("n-test", true));
    assert!(drain(&n, "code").is_empty());
}

#[test]
fn a_lost_workspace_is_a_final_answer() {
    let dir = tempfile::tempdir().unwrap();
    let (mut r, mut pair) = running(&dir);
    r.request(&mut pair, &line("worker"), request()).unwrap();
    pair.complete(
        &mut r,
        Response::Refused {
            reason: Refusal::EnvironmentLost,
        },
    );
    assert_eq!(r.state(), State::Held(Reason::Lost));
    let mut next = request();
    next.request_id = "next".into();
    r.request(&mut pair, &line("worker"), next).unwrap();
    assert!(matches!(
        pair.replies.last().unwrap().response,
        Response::Refused {
            reason: Refusal::EnvironmentLost
        }
    ));
    assert_eq!(pair.effects, 1);
}

#[test]
fn an_acknowledged_effect_holds_only_its_own_worker() {
    let dir = tempfile::tempdir().unwrap();
    let (n, _, _rx) = online_pair(&dir);
    assert!(!p::valid_operation_id(storage::REVIEWED));
    assert_eq!(n.reviewed("n-test", "later"), None);
    n.db.write_with(|tx| review(tx, "n-test", "first", 4))
        .unwrap();
    assert_eq!(n.reviewed("n-test", "first"), None);
    assert_eq!(n.reviewed("n-test", "later"), Some(4));
    n.db.write_with(|tx| review(tx, "n-test", "later", u64::MAX))
        .unwrap();
    assert_eq!(n.reviewed("n-test", "third"), Some(u64::MAX));
    n.db.write_with(|tx| review(tx, "n-local", "first", 4))
        .unwrap();
    assert_eq!(n.reviewed("n-local", "later"), None);
}

fn send_tool(n: &Network, command: Command) {
    n.accept(
        &line("worker"),
        Frame::Runtime {
            frame: Runtime::ExecutionRequest {
                request: Box::new(RuntimeRequest {
                    command,
                    ..request()
                }),
            },
        },
    )
    .unwrap();
}

#[test]
fn failed_poll_rechecks_without_an_empty_dismissal() {
    let dir = tempfile::tempdir().unwrap();
    let (n, _, _rx) = online_pair(&dir);
    send_tool(
        &n,
        Command::Events {
            after: 0,
            wait_ms: 100,
        },
    );
    reply_to(
        &n,
        "code",
        Response::Call {
            response: p::Response::Closed,
        },
    );
    assert!(n.ticket("n-test").unwrap().is_none());
    proof(&n, 1, Scope::from_binding(&binding()));
    assert!(n.allowed("n-test", false));
}

#[test]
fn missing_after_review_does_not_trap_the_worker() {
    let dir = tempfile::tempdir().unwrap();
    let (n, _, _rx) = online_pair(&dir);
    send_tool(&n, request().command);
    reply_to(&n, "code", result(p::Outcome::Unknown));
    let ticket = n.ticket("n-test").unwrap().unwrap();
    n.acknowledge("n-test", &ticket, |_| Ok(())).unwrap();
    proof(&n, 1, Scope::from_binding(&binding()));
    send_tool(&n, request().command);
    assert!(matches!(
        reply_to(&n, "code", result(p::Outcome::Missing)),
        Action::Call {
            command: Command::Observe { .. },
            ..
        }
    ));
    assert!(n.ticket("n-test").unwrap().is_none());
    // Nothing new is in doubt, so the binding needs no second check either.
    assert!(n.allowed("n-test", false));
}

fn successor() -> BindingV1 {
    let mut next = binding();
    next.revision += 1;
    next.environment.incarnation = "replacement".into();
    next.environment.id = "fresh".into();
    next
}

#[test]
fn recovery_changes_only_the_lifetime() {
    let intent = RecoveryV1 {
        schema: 1,
        phase: "recovering".into(),
        operation_id: "op".into(),
        previous: binding(),
    };
    assert!(intent.accepts(&successor()));
    for change in 0..10 {
        let mut b = successor();
        match change {
            0 => b.workspace.worktree_id = "n-other".into(),
            1 => b.workspace.cwd = "/other".into(),
            2 => b.runtime.machine_id = "other".into(),
            3 => b.environment.machine_id = "other".into(),
            4 => b.environment.executor_digest = format!("sha256:{}", "f".repeat(64)),
            5 => b.revision += 1,
            6 => b.environment.incarnation = binding().environment.incarnation,
            7 => b.environment.id = binding().environment.id,
            8 => b.id = "foreign".into(),
            _ => b.access = ExecutionAccess::Host,
        }
        assert!(!intent.accepts(&b), "{change}");
    }
}

#[test]
fn recovery_after_a_cut_keeps_the_call_unknown_and_the_same_recovery_id() {
    let dir = tempfile::tempdir().unwrap();
    let (n, mut v, _rx) = online_pair(&dir);
    send_tool(&n, request().command);
    reply_to(
        &n,
        "code",
        Response::Refused {
            reason: Refusal::EnvironmentLost,
        },
    );
    let id = n.recovery_id("n-test").unwrap().unwrap();
    let ticket = n.ticket("n-test").unwrap().unwrap();
    assert!(n.recover_workspace("n-test", &id, |_| Ok(())).is_err());
    v.exited = true;
    n.worker(&line("worker"), &v).unwrap();
    assert!(n.recover_workspace("n-test", "wrong", |_| Ok(())).is_err());
    assert!(n.recover_workspace("n-other", &id, |_| Ok(())).is_err());
    assert!(
        n.recover_workspace("n-test", &id, |_| anyhow::bail!("cut"))
            .is_err()
    );
    assert!(drain(&n, "code").is_empty());
    n.recover_workspace("n-test", &id, |_| Ok(())).unwrap();
    assert!(n.recover_workspace("n-test", &id, |_| Ok(())).is_err());
    let Frame::Command {
        command: Control::Execution { request: first, .. },
    } = drain(&n, "code").pop().unwrap()
    else {
        panic!()
    };
    assert!(
        matches!(&first.action,Action::Recover{session_id,intent} if session_id=="n-test" && intent.previous==binding() && intent.operation_id==id)
    );
    drop(n);
    let (n, _rx) = reopen(&dir);
    assert!(n.place("worker", &mut launch()).is_err());
    assert!(drain(&n, "code").is_empty());
    n.recover_workspace("n-test", &id, |_| Ok(())).unwrap();
    let mut wrong = successor();
    wrong.workspace.cwd = "/foreign".into();
    assert!(
        first.action
            == reply_to(
                &n,
                "code",
                Response::Prepared {
                    binding: Box::new(wrong)
                }
            )
    );
    assert!(!n.allowed("n-test", true));
    n.recover_workspace("n-test", &id, |_| Ok(())).unwrap();
    assert!(
        first.action
            == reply_to(
                &n,
                "code",
                Response::Prepared {
                    binding: Box::new(successor())
                }
            )
    );
    assert!(n.recovery_id("n-test").unwrap().is_none());
    assert!(n.recover_workspace("n-test", &id, |_| Ok(())).is_err());
    assert_eq!(
        n.ticket("n-test").unwrap().as_deref(),
        Some(ticket.as_str())
    );
    assert!(n.place("worker", &mut launch()).is_err());
    assert!(drain(&n, "code").is_empty());
    n.acknowledge("n-test", &ticket, |_| Ok(())).unwrap();
    let mut l = launch();
    assert!(n.place("worker", &mut l).is_err());
    assert!(
        matches!(reply_to(&n,"code",Response::Call{response:p::Response::Ready{
        scope:Scope::from_binding(&successor()),initialization:json!({}),event_cursor:0
    }}),Action::Call{binding:b,command:Command::Describe,..} if *b==successor())
    );
    n.place("worker", &mut l).unwrap();
    assert_eq!(l.split_binding(), Some(&successor()));
    v.binding.launch = l;
    v.binding.worker = Some("next".into());
    v.previous_worker = Some("current".into());
    v.exited = false;
    n.worker(&line("worker"), &v).unwrap();
    let mut repeated = request();
    repeated.worker_epoch = "next".into();
    repeated.binding = successor();
    n.accept(
        &line("worker"),
        Frame::Runtime {
            frame: Runtime::ExecutionRequest {
                request: Box::new(repeated),
            },
        },
    )
    .unwrap();
    assert!(drain(&n, "code").is_empty());
}

// The line of a slow Machine takes nothing for a while. No frame may be lost
// or change its place, and the line stays.
#[test]
fn a_full_line_keeps_its_frames_in_order() {
    let root = tempfile::tempdir().unwrap();
    let n = network(database(&root));
    let (tx, _rx) = std::sync::mpsc::sync_channel(1);
    n.online(line("worker"), tx).unwrap();
    for id in ["a", "b", "c"] {
        let mut request = request();
        request.request_id = id.into();
        n.accept(
            &line("worker"),
            Frame::Runtime {
                frame: Runtime::ExecutionRequest {
                    request: Box::new(request),
                },
            },
        )
        .unwrap();
    }
    let mut seen = vec![];
    for room in [1, 0, 5] {
        let mut left = room;
        n.flush(&line("worker"), &mut |text| {
            if left == 0 {
                return Err(machine_link::Error::Busy);
            }
            left -= 1;
            let v: serde_json::Value = serde_json::from_str(text).unwrap();
            seen.push(
                v["frame"]["reply"]["request_id"]
                    .as_str()
                    .unwrap()
                    .to_owned(),
            );
            Ok(())
        })
        .unwrap();
    }
    assert_eq!(seen, ["a", "b", "c"]);
}

fn to(code: &str, digest: char) -> Target {
    Target {
        service: "service".into(),
        worker: "worker".into(),
        code: code.into(),
        workspace: "project".into(),
        source_path: "/source".into(),
        executor_digest: format!("sha256:{}", digest.to_string().repeat(64)),
        worker_service: None,
    }
}
fn two_hands(db: Journal, digest: char) -> Network {
    let all = vec![to("code", digest), to("far", digest)];
    Network::heads(db, all, Default::default()).unwrap()
}
fn up(n: &Network, machine: &str, generation: u64) {
    let (tx, rx) = std::sync::mpsc::sync_channel(1);
    std::mem::forget(rx);
    let machine = machine.to_owned();
    n.online(
        Line {
            machine,
            generation,
        },
        tx,
    )
    .unwrap();
}
fn on(code: &str, s: &str) -> BindingV1 {
    let mut b = binding();
    b.environment.machine_id = code.into();
    b.workspace.worktree_id = s.into();
    b
}
/// Runs the session up to its first worker.
fn start_on(n: &Network, db: &Journal, s: &str, code: &str) -> machine_link::View {
    db.write_with(|tx| n.choose(tx, s, "worker", code, "/source"))
        .unwrap();
    assert!(reserved(db, s).unwrap(), "no release may start it locally");
    assert_eq!(n.state(s).unwrap(), None, "nothing was asked yet");
    let mut launch = StartSession {
        session_id: s.into(),
        ..launch()
    };
    assert!(n.place("worker", &mut launch).is_err());
    let runtime = intent().runtime;
    reply_to(n, "worker", Response::RuntimePrepared { runtime });
    let binding = Box::new(on(code, s));
    assert!(n.place("worker", &mut launch).is_err());
    let asked = reply_to(n, code, Response::Prepared { binding });
    assert!(matches!(asked, Action::Prepare { .. }));
    n.place("worker", &mut launch).unwrap();
    let view = machine_link::View::new(machine_link::Session {
        account: "fixture".into(),
        epoch: 1,
        worker: Some("current".into()),
        launch,
    })
    .unwrap();
    n.worker(&line("worker"), &view).unwrap();
    assert!(n.allowed(s, false));
    view
}

#[test]
fn sessions_of_one_head_keep_their_own_hands() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = two_hands(db.clone(), 'a');
    for m in ["worker", "code", "far"] {
        up(&n, m, 1);
        assert!(!n.code_only(m), "a Machine with files also runs workers");
    }
    start_on(&n, &db, "n-one", "code");
    start_on(&n, &db, "n-two", "far");
    n.offline(&line("far"));
    assert!(n.allowed("n-one", false), "the other Machine is there");
    assert!(!n.allowed("n-two", false));
    assert_eq!(
        n.state("n-two").unwrap(),
        Some(State::Held(Reason::CodeOffline))
    );
    assert!(n.both_online("n-one") && !n.both_online("n-two"));
}

#[test]
fn hands_keep_the_executor_of_their_workspace() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = two_hands(db.clone(), 'a');
    for m in ["worker", "code", "far"] {
        up(&n, m, 1);
    }
    let mut view = start_on(&n, &db, "n-one", "code");
    view.exited = true;
    n.worker(&line("worker"), &view).unwrap();
    drop(n);
    // A later release of the Machine brings another executor.
    let n = two_hands(db.clone(), 'b');
    for m in ["worker", "code", "far"] {
        up(&n, m, 1);
    }
    let mut launch = StartSession {
        session_id: "n-one".into(),
        ..launch()
    };
    assert!(n.place("worker", &mut launch).is_err());
    let scope = Scope::from_binding(&on("code", "n-one"));
    let ready = Response::Call {
        response: p::Response::Ready {
            scope,
            initialization: json!({}),
            event_cursor: 0,
        },
    };
    let asked = reply_to(&n, "code", ready);
    assert!(matches!(asked, Action::Call { binding, .. } if *binding == on("code", "n-one")));
    n.place("worker", &mut launch).unwrap();
    assert_eq!(launch.split_binding(), Some(&on("code", "n-one")));
    drop(n);
    // Without its Machine the session is held, and never placed elsewhere.
    let n = Network::heads(db, vec![to("far", 'b')], Default::default()).unwrap();
    for m in ["worker", "far"] {
        up(&n, m, 1);
    }
    assert!(n.place("worker", &mut launch).is_err());
    assert_eq!(
        n.state("n-one").unwrap(),
        Some(State::Held(Reason::InvalidBinding))
    );
}

#[test]
fn a_head_is_never_a_place_for_files() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let good = [to("code", 'a'), to("far", 'a')];
    let mut turned = good[1].clone();
    (turned.worker, turned.code) = ("far".into(), "worker".into());
    for targets in [
        vec![],
        vec![good[0].clone(), good[0].clone()],
        vec![good[0].clone(), turned],
    ] {
        assert!(Network::heads(db.clone(), targets, Default::default()).is_err());
    }
}

fn ask_on(n: &Network, s: &str, code: &str, id: &str, method: &str, params: serde_json::Value) {
    let request = Box::new(RuntimeRequest {
        session_id: s.into(),
        worker_epoch: "current".into(),
        request_id: id.into(),
        binding: on(code, s),
        command: Command::Invoke {
            invocation: p::Invocation {
                operation_id: format!("op-{id}"),
                method: method.into(),
                params,
            },
            wait_ms: 20,
        },
    });
    let frame = Runtime::ExecutionRequest { request };
    n.accept(&line("worker"), Frame::Runtime { frame }).unwrap();
}
fn launch_of(s: &str) -> StartSession {
    StartSession {
        session_id: s.into(),
        ..launch()
    }
}
fn all_up(db: &Journal) -> Network {
    let n = two_hands(db.clone(), 'a');
    for m in ["worker", "code", "far"] {
        up(&n, m, 1);
    }
    n
}
fn asked(n: &Network, m: &str) -> Vec<Action> {
    drain(n, m)
        .into_iter()
        .filter_map(|f| match f {
            Frame::Command {
                command: Control::Execution { request, .. },
            } => Some(request.action),
            _ => None,
        })
        .collect()
}

#[test]
fn a_removed_project_holds_only_its_own_sessions() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    let mut gone = start_on(&n, &db, "n-one", "code");
    let stays = start_on(&n, &db, "n-two", "far");
    drop(n);
    let n = Network::heads(db.clone(), vec![to("far", 'a')], Default::default()).unwrap();
    for m in ["worker", "far"] {
        up(&n, m, 1);
    }
    // Any other answer than these closes the line of all its sessions.
    n.worker(&line("worker"), &gone).unwrap();
    n.worker(&line("worker"), &stays).unwrap();
    assert_eq!(
        n.state("n-one").unwrap(),
        Some(State::Held(Reason::InvalidBinding))
    );
    assert!(!n.allowed("n-one", false));
    assert_eq!(n.state("n-two").unwrap(), Some(State::Verifying));
    gone.exited = true;
    n.ended(&gone).unwrap();
    n.worker(&line("worker"), &gone).unwrap();
}

#[test]
fn a_refusal_for_now_is_asked_again() {
    for reason in [Refusal::Capacity, Refusal::Unavailable] {
        for first in [true, false] {
            let root = tempfile::tempdir().unwrap();
            let db = database(&root);
            let mut n = all_up(&db);
            db.write_with(|tx| n.choose(tx, "n-one", "worker", "code", "/source"))
                .unwrap();
            let mut l = launch_of("n-one");
            let no = || Response::Refused { reason };
            let ready = || Response::RuntimePrepared {
                runtime: intent().runtime,
            };
            assert!(n.place("worker", &mut l).is_err());
            if first {
                reply_to(&n, "worker", no());
            } else {
                reply_to(&n, "worker", ready());
                reply_to(&n, "code", no());
                // A restart must not make it final either.
                drop(n);
                n = all_up(&db);
            }
            assert!(!matches!(
                n.state("n-one").unwrap(),
                Some(State::Held(Reason::InvalidBinding))
            ));
            n.waited();
            assert!(n.place("worker", &mut l).is_err());
            if first {
                reply_to(&n, "worker", ready());
            }
            let binding = Box::new(on("code", "n-one"));
            let again = reply_to(&n, "code", Response::Prepared { binding });
            assert!(matches!(again, Action::Prepare { .. }));
            n.place("worker", &mut l).unwrap();
        }
    }
    // One that cannot pass stays.
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    db.write_with(|tx| n.choose(tx, "n-one", "worker", "code", "/source"))
        .unwrap();
    assert!(n.place("worker", &mut launch_of("n-one")).is_err());
    let runtime = intent().runtime;
    reply_to(&n, "worker", Response::RuntimePrepared { runtime });
    let reason = Refusal::WorkspaceUnavailable;
    reply_to(&n, "code", Response::Refused { reason });
    assert!(n.place("worker", &mut launch_of("n-one")).is_err());
    assert!(asked(&n, "code").is_empty());
}

#[test]
fn a_refused_check_of_a_workspace_is_repeated() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    let mut v = start_on(&n, &db, "n-one", "code");
    v.exited = true;
    n.worker(&line("worker"), &v).unwrap();
    assert!(n.place("worker", &mut launch_of("n-one")).is_err());
    let reason = Refusal::Unavailable;
    reply_to(&n, "code", Response::Refused { reason });
    assert_eq!(
        n.state("n-one").unwrap(),
        Some(State::Held(Reason::Interrupted))
    );
    assert!(asked(&n, "code").is_empty(), "not at once");
}

#[test]
fn a_full_queue_leaves_no_command_in_doubt() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    let names: Vec<String> = (0..12).map(|i| format!("n-s{i}")).collect();
    for s in &names {
        start_on(&n, &db, s, "code");
    }
    // A busy session and another one on the same Machine.
    for i in 0..14 {
        ask_on(&n, "n-s0", "code", &format!("a{i}"), "x", json!({}));
    }
    for i in 0..11 {
        ask_on(&n, "n-s1", "code", &format!("b{i}"), "x", json!({}));
    }
    assert_eq!(asked(&n, "code").len(), 25);
    drop(drain(&n, "worker"));
    for s in &names[2..] {
        for i in 0..LIMIT {
            ask_on(&n, s, "code", &format!("{s}-{i}"), "x", json!({}));
        }
    }
    for s in &names {
        assert_eq!(n.state(s).unwrap(), Some(State::Running), "{s}");
    }
    let refused = drain(&n, "worker");
    assert!(!refused.is_empty());
    for frame in refused {
        let Frame::Runtime {
            frame: Runtime::ExecutionReply { reply },
        } = frame
        else {
            panic!()
        };
        // The worker asks again after this, and nothing was recorded.
        assert!(
            reply.response
                == Response::Refused {
                    reason: Refusal::Capacity
                }
        );
    }
}

/// What the Machine `code` was asked, in the words of its process protocol.
fn asked_of(action: &Action) -> (&str, &str) {
    match action {
        Action::Call {
            command: Command::Invoke { invocation, .. },
            ..
        } => (
            invocation.method.as_str(),
            invocation.params["processId"].as_str().unwrap(),
        ),
        Action::Call {
            command: Command::Observe { operation_id, .. },
            ..
        } => ("observe", operation_id),
        _ => panic!("no command"),
    }
}
fn said(reply: serde_json::Value) -> Response {
    result(p::Outcome::Completed { reply })
}
fn now_stopping(db: &Journal) -> Option<Stopped> {
    db.read_with(|tx| stopping(tx, "n-one")).unwrap()
}
fn begun(n: &Network, db: &Journal, process: &str) -> machine_link::View {
    let v = start_on(n, db, "n-one", "code");
    let start = |id: &str| json!({"processId": id});
    ask_on(n, "n-one", "code", "a", "process/start", start(process));
    reply_to(n, "code", said(json!({"result":{}})));
    let server = start("cowboy-worker-mcp-1");
    ask_on(n, "n-one", "code", "b", "process/start", server);
    reply_to(n, "code", said(json!({"result":{}})));
    v
}

#[test]
fn a_stop_is_carried_out_whatever_became_of_the_worker() {
    for how in ["connected", "held", "away", "restart", "exited", "hands"] {
        let root = tempfile::tempdir().unwrap();
        let db = database(&root);
        let mut n = all_up(&db);
        let mut v = begun(&n, &db, "long");
        n.end_commands().unwrap();
        assert!(asked(&n, "code").is_empty(), "nobody wants its end");
        match how {
            "away" | "restart" => n.offline(&line("worker")),
            "exited" => {
                v.exited = true;
                n.worker(&line("worker"), &v).unwrap();
            }
            "held" => {
                ask_on(&n, "n-one", "code", "c", "x", json!({}));
                reply_to(&n, "code", result(p::Outcome::Unknown));
                assert_eq!(
                    n.state("n-one").unwrap(),
                    Some(State::Held(Reason::UnknownCall))
                );
            }
            "hands" => n.offline(&line("code")),
            _ => {}
        }
        db.write_with(|tx| wish(tx, "n-one")).unwrap();
        let waits = Some(Stopped::Asked("code".into()));
        assert_eq!(now_stopping(&db), waits, "{how}");
        let mut generation = 1;
        if how == "restart" {
            drop(n);
            n = two_hands(db.clone(), 'a');
            up(&n, "code", 1);
        } else if how == "hands" {
            n.end_commands().unwrap();
            generation = 2;
            up(&n, "code", 2);
        }
        n.end_commands().unwrap();
        assert_eq!(n.stop_news(|_| true), ["n-one"]);
        let code = Line {
            machine: "code".into(),
            generation,
        };
        let ask = |response: Response| {
            let frames = flushed(&n, "code", generation);
            let asks = frames.into_iter().filter_map(|f| match f {
                Frame::Command {
                    command:
                        Control::Execution {
                            request_id,
                            request,
                        },
                } => Some((request_id, request.action)),
                _ => None,
            });
            // The relay checks its own workspace on the same line.
            let mine: Vec<_> = asks.filter(|(id, _)| id.starts_with("stop-")).collect();
            let [(id, action)] = &mine[..] else {
                panic!("{how}: {}", mine.len())
            };
            let event = event(id, response);
            n.accept(&code, Frame::Event { event }).unwrap();
            let (method, process) = asked_of(action);
            (method.to_owned(), process.to_owned())
        };
        let want = |method: &str| (method.to_owned(), "long".to_owned());
        assert_eq!(
            ask(said(json!({"result":{"running":true}}))),
            want("process/terminate")
        );
        assert_eq!(now_stopping(&db), waits, "an answer is no proof");
        assert_eq!(
            ask(said(json!({"result":{"closed":true}}))),
            want("process/read")
        );
        n.end_commands().unwrap();
        assert_eq!(now_stopping(&db), Some(Stopped::Ended), "{how}");
        assert_eq!(n.stop_news(|_| true), ["n-one"]);
        n.end_commands().unwrap();
        let left = flushed(&n, "code", generation);
        assert!(
            left.is_empty() || how != "connected",
            "the tool server goes on"
        );
        assert!(n.stop_news(|_| true).is_empty());
    }
}

#[test]
fn a_command_nobody_knows_is_over_only_if_its_start_arrived() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    begun(&n, &db, "lost");
    db.write_with(|tx| wish(tx, "n-one")).unwrap();
    n.end_commands().unwrap();
    let unknown = || said(json!({"error":{"code":-32600,"message":"unknown process id lost"}}));
    reply_to(&n, "code", unknown());
    reply_to(&n, "code", unknown());
    let ask = reply_to(&n, "code", result(p::Outcome::Missing));
    assert_eq!(asked_of(&ask), ("observe", "op-a"));
    n.end_commands().unwrap();
    // Its start can still be on the way.
    assert_eq!(now_stopping(&db), Some(Stopped::Asked("code".into())));
    n.stops_due();
    n.end_commands().unwrap();
    reply_to(&n, "code", unknown());
    reply_to(&n, "code", unknown());
    reply_to(&n, "code", said(json!({"result":{}})));
    // It had begun after the look, so it is ended and looked at again.
    reply_to(&n, "code", said(json!({"result":{"running":true}})));
    reply_to(&n, "code", unknown());
    n.end_commands().unwrap();
    assert_eq!(now_stopping(&db), Some(Stopped::Ended));
}

#[test]
fn a_stop_holds_for_its_turn_and_not_for_the_next() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    start_on(&n, &db, "n-one", "code");
    let start = |id: &str| {
        let params = json!({"processId": id});
        ask_on(&n, "n-one", "code", id, "process/start", params);
        n.end_commands().unwrap();
        asked(&n, "code").len()
    };
    db.write_with(|tx| wish(tx, "n-one")).unwrap();
    drain(&n, "worker");
    assert_eq!(start("late"), 0, "asked for after the Stop");
    // Neither refused nor unknown: it would be repeated, or need a person.
    assert!(drain(&n, "worker").iter().any(|f| matches!(f,
        Frame::Runtime { frame: Runtime::ExecutionReply { reply } }
            if matches!(&reply.response, Response::Call { response: p::Response::Operation {
                outcome: p::Outcome::Completed { reply } } } if reply["error"].is_object()))));
    assert_eq!(now_stopping(&db), Some(Stopped::Ended));
    db.write_with(|tx| go_on(tx, "n-one")).unwrap();
    assert_eq!(start("next"), 1);
    assert_eq!(now_stopping(&db), None);
}

#[test]
fn a_deleted_session_leaves_no_keeper() {
    let root = tempfile::tempdir().unwrap();
    let db = database(&root);
    let n = all_up(&db);
    let mut v = start_on(&n, &db, "n-one", "code");
    v.exited = true;
    n.worker(&line("worker"), &v).unwrap();
    let done = || db.read_with(|tx| closed(tx, "n-one")).unwrap();
    assert!(!done());
    assert_eq!(n.close("n-one").unwrap(), Closing::Asked);
    assert_eq!(n.close("n-one").unwrap(), Closing::Asked, "once");
    // The line goes before the answer comes. The same close is asked again.
    assert_eq!(asked(&n, "code").len(), 1);
    n.offline(&line("code"));
    assert_eq!(
        n.state("n-one").unwrap(),
        Some(State::Held(Reason::UnconfirmedClose))
    );
    assert_eq!(n.close("n-one").unwrap(), Closing::Offline);
    assert!(!done() && n.place("worker", &mut launch_of("n-one")).is_err());
    up(&n, "code", 2);
    assert_eq!(n.close("n-one").unwrap(), Closing::Asked);
    let Some(Frame::Command {
        command: Control::Execution {
            request_id,
            request,
        },
    }) = flushed(&n, "code", 2).pop()
    else {
        panic!()
    };
    assert!(
        matches!(&request.action, Action::Close { binding, .. } if **binding == on("code", "n-one"))
    );
    let code = Line {
        machine: "code".into(),
        generation: 2,
    };
    n.accept(
        &code,
        Frame::Event {
            event: event(&request_id, Response::Closed),
        },
    )
    .unwrap();
    assert!(done());
    assert_eq!(n.close("n-one").unwrap(), Closing::Done);

    // A project that is no longer set up, and one without a workspace yet.
    let v = start_on(&all_up(&db), &db, "n-two", "far");
    drop(v);
    let n = Network::heads(db.clone(), vec![to("code", 'a')], Default::default()).unwrap();
    for m in ["worker", "code"] {
        up(&n, m, 1);
    }
    assert_eq!(n.close("n-two").unwrap(), Closing::Offline);
    up(&n, "far", 1);
    assert_eq!(n.close("n-two").unwrap(), Closing::Asked);
    assert!(matches!(&asked(&n, "far")[..], [Action::Close { .. }]));
    db.write_with(|tx| n.choose(tx, "n-three", "worker", "code", "/source"))
        .unwrap();
    assert_eq!(n.close("n-three").unwrap(), Closing::Done);
    assert!(n.place("worker", &mut launch_of("n-three")).is_err());
    let runtime = intent().runtime;
    reply_to(&n, "worker", Response::RuntimePrepared { runtime });
    let reason = Refusal::Capacity;
    reply_to(&n, "code", Response::Refused { reason });
    assert_eq!(n.close("n-three").unwrap(), Closing::Asked);
    assert!(matches!(
        &asked(&n, "code")[..],
        [Action::AbandonPreparation { .. }]
    ));
}
fn flushed(n: &Network, m: &str, generation: u64) -> Vec<Frame> {
    let mut seen = vec![];
    let line = Line {
        machine: m.into(),
        generation,
    };
    n.flush(&line, &mut |text| {
        seen.push(Frame::decode(FromPeer::Controller, text).unwrap());
        Ok(())
    })
    .unwrap();
    seen
}
