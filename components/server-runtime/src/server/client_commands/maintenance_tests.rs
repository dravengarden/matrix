//! The maintenance of an operator, with both kinds of sessions: a turn runs in
//! each and two prompts wait. The Machine of the target is this test.
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::sync::atomic::{AtomicBool, Ordering};

use axum::extract::{Extension, Path, State as Shared};
use tokio::{net::UnixStream, sync::watch, task::JoinHandle};

use super::{
    clears::{soon, until},
    *,
};
use crate::{
    execution_environment::{ExecutionBinding, RecoveryV1},
    local_operator::Grant,
    machine_protocol::{
        MACHINE_PROTOCOL_VERSION, MachineCommand, MachineEvent,
        execution::{Action, Refusal as TargetRefusal, Response},
    },
    server::{
        execution::recovery, peer_notices::tests::worker, send_delivery::tests::connect_workers,
    },
};

const TARGET: &str = "target";

struct Maintenance {
    desk: Desk,
    grant: Arc<Grant>,
    asked: mpsc::UnboundedReceiver<&'static str>,
    /// The target answers the recovery.
    ready: Arc<AtomicBool>,
    _worker: UnixStream,
    _runtime: mpsc::UnboundedReceiver<MachineCommand>,
    _directory: tempfile::TempDir,
    _stop: watch::Sender<bool>,
    _reports: JoinHandle<()>,
}

/// Only the Service account can read it.
fn grant(directory: &std::path::Path) -> Grant {
    use std::io::Write;
    let private = std::fs::Permissions::from_mode(0o700);
    std::fs::set_permissions(directory, private).unwrap();
    let mut options = std::fs::OpenOptions::new();
    let file = options.write(true).create_new(true).mode(0o600);
    let mut file = file.open(directory.join("grant.json")).unwrap();
    let policy = json!({"schema": 1, "generation": "0".repeat(64)});
    file.write_all(policy.to_string().as_bytes()).unwrap();
    let live = Arc::new(AtomicBool::new(true));
    Grant::capture(directory, crate::local_operator::uid(), live).unwrap()
}

/// The Machine that has the environments of the sessions. Says what it is asked.
fn target(state: &Arc<AppState>, ready: Arc<AtomicBool>) -> mpsc::UnboundedReceiver<&'static str> {
    let (sender, mut commands) = mpsc::unbounded_channel();
    let (id, epoch) = (TARGET.to_owned(), "epoch".to_owned());
    let control = &state.machine_control;
    let connection = control.install(id, epoch, false, MACHINE_PROTOCOL_VERSION, sender);
    let (tell, asked) = mpsc::unbounded_channel();
    let state = Arc::clone(state);
    tokio::spawn(async move {
        while let Some(command) = commands.recv().await {
            let MachineCommand::Execution {
                request_id,
                request,
            } = command
            else {
                continue;
            };
            let (what, response) = match request.action {
                Action::SelectEnvironment { .. } => ("select", Response::EnvironmentSelected),
                Action::Recover { .. } if !ready.load(Ordering::SeqCst) => {
                    let reason = TargetRefusal::Unavailable;
                    ("recover", Response::Refused { reason })
                }
                Action::Recover { intent, .. } => {
                    let mut binding = intent.previous;
                    binding.revision += 1;
                    binding.environment.id = "environment-two".into();
                    binding.environment.incarnation = "incarnation-two".into();
                    ("recover", Response::Prepared { binding })
                }
                _ => ("something else", Response::CleanupAccepted),
            };
            let _ = tell.send(what);
            let answer = MachineEvent::ExecutionResponse {
                request_id,
                response: Box::new(response),
            };
            state.machine_control.record_remote(&connection, answer);
        }
    });
    asked
}

fn binding(session: &str, meta: &SessionMeta) -> ExecutionBinding {
    let mut binding = crate::execution_environment::fixture().decode().unwrap();
    binding.runtime.machine_id = meta.machine_id.clone();
    binding.runtime.cwd = meta.cwd.clone();
    binding.environment.machine_id = TARGET.into();
    binding.workspace.worktree_id = session.into();
    ExecutionBinding::from_record(serde_json::to_value(binding).unwrap())
}

impl Maintenance {
    async fn new() -> Self {
        let fixture = document_fixture().await;
        for id in [HUB, ACTOR] {
            let hub = Hub::new();
            let mut meta = crate::server::capability_exposure::test_support::register(
                &hub,
                id,
                "test-native",
                false,
            );
            let mut behavior = crate::provider_behavior::legacy_behavior("codex");
            let digest = format!("sha256:{}", "ab".repeat(32));
            let execution = json!({"interface": "jsonrpc_v1", "executor_digests": [digest]});
            behavior.execution = Some(serde_json::from_value(execution).unwrap());
            meta.provider_behavior = Some(behavior);
            meta.execution_binding = Some(binding(id, &meta));
            meta.require_runtime_launch().unwrap();
            add_meta(&fixture, meta).await;
        }
        let mut desk = Desk::of(fixture, "test-native").await;
        let hub = desk.hub().clone();
        let reports = Reports::new(Arc::clone(&desk.host), SCOPE.into(), hub.clone());
        let (stop, stopped) = watch::channel(false);
        let reports = tokio::spawn(reports.run(stopped));
        let workers = [HUB, ACTOR].map(|id| {
            let mut snapshot = worker(id, "busy");
            let meta = hub.session_info(id).unwrap().meta;
            let launch = json!({
                "session_id": id, "provider": meta.provider, "cwd": meta.cwd,
                "provider_version": meta.provider_version,
                "provider_generation_digest": meta.provider_generation_digest,
                "provider_behavior": meta.provider_behavior,
                "generation": "test-generation", "execution_binding": meta.execution_binding,
            });
            snapshot.launch = Some(serde_json::from_value(launch).unwrap());
            snapshot.current_turn_id = Some("turn-1".into());
            snapshot
        });
        let (_, peer) = connect_workers(&desk.fixture, workers.into()).await;
        for session in [HUB, ACTOR] {
            until("a turn", || hub.status(session) == Some(Status::Busy)).await;
            for cmid in ["a", "b"] {
                assert!(desk.ask(session, &submit(cmid)).await);
            }
        }
        until("the actor hears of the turn", || desk.state().flight.taken).await;
        let state = &desk.fixture.state;
        let ready = Arc::new(AtomicBool::new(true));
        let asked = target(state, Arc::clone(&ready));
        let (sender, runtime) = mpsc::unbounded_channel();
        let id = hub.session_info(ACTOR).unwrap().meta.machine_id;
        let version = MACHINE_PROTOCOL_VERSION;
        (state.machine_control).install(id, "epoch".into(), false, version, sender);
        let directory = tempfile::tempdir().unwrap();
        Self {
            grant: Arc::new(grant(directory.path())),
            desk,
            asked,
            ready,
            _worker: peer,
            _runtime: runtime,
            _directory: directory,
            _stop: stop,
            _reports: reports,
        }
    }

    /// The command of the operator, with what they read before.
    async fn recover(&self, session: &str, intent: &RecoveryV1) -> (StatusCode, String) {
        let request = json!({"intent": intent, "interrupt_active_turn": true});
        let done = recovery::recover(
            Shared(Arc::clone(&self.desk.fixture.state)),
            Path(session.to_owned()),
            Extension(Arc::clone(&self.grant)),
            Json(serde_json::from_value(request).unwrap()),
        );
        let response = soon("the maintenance", done).await;
        let status = response.status();
        let body = axum::body::to_bytes(response.into_body(), 1 << 20).await;
        (status, String::from_utf8(body.unwrap().to_vec()).unwrap())
    }

    fn intent(&self, session: &str) -> RecoveryV1 {
        RecoveryV1 {
            schema: 1,
            phase: "recovering".into(),
            operation_id: "repair-1".into(),
            previous: self.binding(session).decode().unwrap(),
        }
    }

    fn binding(&self, session: &str) -> ExecutionBinding {
        let info = self.desk.hub().session_info(session).unwrap();
        info.meta.execution_binding.unwrap()
    }

    /// The Store has the binding that the Hub shows.
    async fn is_stored(&self, session: &str) -> bool {
        let (store, shown) = (&self.desk.fixture.state.store, self.binding(session));
        let (store, record) = (store.as_ref().unwrap(), shown.record());
        let same = store.commit_execution_binding(session, record, record);
        same.await.unwrap()
    }

    fn asked(&mut self) -> Vec<&'static str> {
        std::iter::from_fn(|| self.asked.try_recv().ok()).collect()
    }

    /// Nothing leaves either session, whatever else happens to it.
    async fn nothing_leaves(&mut self) {
        self.desk.drain().await;
        assert_eq!(self.desk.scalar("SELECT count(*) FROM effects"), 0);
        assert!(self.desk.state().sent.is_none());
        assert!(self.desk.left.try_recv().is_err());
    }
}

#[tokio::test]
async fn nothing_leaves_a_session_that_an_operator_maintains() {
    let mut test = Maintenance::new().await;
    for session in [HUB, ACTOR] {
        let intent = test.intent(session);
        let (status, said) = test.recover(session, &intent).await;
        assert_eq!(status, StatusCode::OK, "{session}: {said}");
        assert!(said.contains("paused_for_inspection"));
        assert_eq!(test.asked(), ["select", "recover"]);
        assert_eq!(test.binding(session).decode().unwrap().revision, 2);
        assert!(test.is_stored(session).await);
    }
    until("the turn ended", || !test.desk.state().flight.taken).await;
    test.nothing_leaves().await;
    for session in [HUB, ACTOR] {
        assert!(test.desk.ask(session, &submit("c")).await);
    }
    test.nothing_leaves().await;
    assert!(test.desk.state().paused);
    let seen = test.desk.seen(ACTOR);
    assert_eq!(seen["count"], 3);
    assert_eq!(seen, test.desk.seen(HUB));

    // The owner lets the queue go on.
    let resume = json!({"type": "set_paused", "paused": false});
    assert!(test.desk.ask(ACTOR, &resume).await);
    assert!(!test.desk.state().paused);
}

/// A queue that cannot be paused fails the maintenance before anything of the
/// session changed. The same request does it later, also after a resume.
#[tokio::test]
async fn maintenance_that_cannot_pause_the_queue_fails_and_changes_nothing() {
    let mut test = Maintenance::new().await;
    let (before, intent) = (test.binding(ACTOR), test.intent(ACTOR));
    let faults: [&[Fault]; 2] = [
        &[Fault::Before, Fault::Before],
        &[Fault::Before, Fault::Before, Fault::Gone],
    ];
    for faults in faults {
        test.desk.fail(faults);
        let (status, said) = test.recover(ACTOR, &intent).await;
        test.desk.commands.faults.lock().clear();
        assert_eq!(status, StatusCode::CONFLICT);
        assert!(
            said.contains("could not be paused for maintenance"),
            "{said}"
        );
        assert_eq!(test.asked(), ["select"]);
        assert_eq!(test.binding(ACTOR), before);
        assert!(test.is_stored(ACTOR).await);
        assert_eq!(test.desk.hub().status(ACTOR), Some(Status::Busy));
        assert!(!test.desk.state().paused);
    }

    // The target cannot do it now, so the session stays without an environment.
    // A resume of the owner sends nothing there, and the repeat pauses again.
    test.ready.store(false, Ordering::SeqCst);
    let (status, _) = test.recover(ACTOR, &intent).await;
    assert_eq!(status, StatusCode::CONFLICT);
    assert_eq!(test.binding(ACTOR).recovery(), Some(intent.clone()));
    assert!(test.desk.state().paused);
    let resume = json!({"type": "set_paused", "paused": false});
    assert!(test.desk.ask(ACTOR, &resume).await);
    assert!(!test.desk.state().paused);
    let state = Arc::clone(&test.desk.fixture.state);
    assert!(recovery::before_dispatch(&state, ACTOR).await.is_err());
    test.ready.store(true, Ordering::SeqCst);
    let (status, said) = test.recover(ACTOR, &intent).await;
    assert_eq!(status, StatusCode::OK, "{said}");
    assert!(test.desk.state().paused);
}
