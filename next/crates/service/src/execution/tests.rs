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
    r.tick(&mut pair, Instant::now() + Duration::from_secs(30))
        .unwrap();
    r.request(&mut pair, &line("worker"), request()).unwrap();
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
    assert_eq!(launch.execution_binding.as_deref(), Some(&binding()));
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
    assert_eq!(n.state("n-test").unwrap(), Some(State::Closing));
    assert!(matches!(
        reply_to(&n, "code", Response::Closed),
        Action::Close { .. }
    ));
    assert_eq!(n.state("n-test").unwrap(), Some(State::Closed));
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
        Some(State::Held(Reason::WorkerOffline))
    );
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
    assert_eq!(
        next.state("n-test").unwrap(),
        Some(State::Held(Reason::CodeOffline))
    );
    assert!(drain(&next, "worker").is_empty());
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
