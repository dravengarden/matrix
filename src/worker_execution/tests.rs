//! The account-sandbox Unix endpoint and the trusted process ledger against
//! a scripted Machine/target relay.

use super::*;
use crate::execution_environment::{
    EnvironmentLocation, ExecutionAccess, RuntimeLocation, WorkspaceLocation,
};
use futures::SinkExt as _;
use std::collections::HashSet;
use tokio_tungstenite::tungstenite::client::IntoClientRequest as _;

fn binding() -> BindingV1 {
    BindingV1 {
        schema: 1,
        id: "binding".into(),
        revision: 1,
        runtime: RuntimeLocation {
            machine_id: "runtime".into(),
            cwd: "/runtime".into(),
        },
        environment: EnvironmentLocation {
            machine_id: "target".into(),
            id: "environment".into(),
            incarnation: "incarnation".into(),
            executor_digest: format!("sha256:{}", "a".repeat(64)),
            protocol: 1,
        },
        workspace: WorkspaceLocation {
            id: "project".into(),
            worktree_id: "session".into(),
            source_path: "/source".into(),
            cwd: "/target".into(),
        },
        access: ExecutionAccess::Project,
        managed: None,
    }
}

/// What the scripted target does with one invocation.
enum Reply {
    Answer(Response),
    Hold,
}

type Handler = Arc<dyn Fn(&Invocation) -> Reply + Send + Sync>;

/// A Machine relay and target keeper answering every request of `client`.
struct Target {
    client: Arc<Client>,
    log: Arc<Mutex<Vec<String>>>,
    held: Arc<Mutex<Vec<RuntimeRequest>>>,
    task: tokio::task::JoinHandle<()>,
}

impl Drop for Target {
    fn drop(&mut self) {
        self.task.abort();
    }
}

fn completed(reply: Value) -> Reply {
    Reply::Answer(Response::Operation {
        outcome: Outcome::Completed { reply },
    })
}

fn answer(client: &Client, request: RuntimeRequest, response: Response) {
    client.complete(RuntimeReply {
        session_id: request.session_id,
        worker_epoch: request.worker_epoch,
        request_id: request.request_id,
        scope: Scope::from_binding(&request.binding),
        response: MachineResponse::Call { response },
    });
}

impl Target {
    fn new(handler: Handler) -> Self {
        let (notify, mut notified) = mpsc::unbounded_channel();
        let client = Client::new("session".into(), "worker".into(), binding(), notify);
        let log = Arc::<Mutex<Vec<String>>>::default();
        let held = Arc::<Mutex<Vec<RuntimeRequest>>>::default();
        let (relay, relay_log, relay_held) =
            (Arc::clone(&client), Arc::clone(&log), Arc::clone(&held));
        let task = tokio::spawn(async move {
            let mut admitted_ops = std::collections::HashSet::<String>::new();
            while notified.recv().await.is_some() {
                for frame in relay.frames(false) {
                    // Delivered to the scripted relay: one send attempt.
                    relay.sending(&frame);
                    let Frame::ExecutionRequest { request } = frame else {
                        continue;
                    };
                    let request = *request;
                    match &request.command {
                        Command::Describe => {
                            let response = Response::Ready {
                                scope: Scope::from_binding(&binding()),
                                initialization: json!({"sessionId": "native"}),
                                event_cursor: 0,
                            };
                            answer(&relay, request, response);
                        }
                        Command::Invoke { invocation, .. } => {
                            let id = invocation.params["processId"].as_str().unwrap_or("");
                            let op_id = invocation.operation_id.clone();
                            relay_log.lock().push(format!("{} {id}", invocation.method));
                            match handler(invocation) {
                                Reply::Answer(response) => {
                                    if matches!(
                                        response,
                                        Response::Operation {
                                            outcome: Outcome::Pending
                                        }
                                    ) {
                                        admitted_ops.insert(op_id);
                                    }
                                    answer(&relay, request, response);
                                }
                                Reply::Hold => {
                                    admitted_ops.insert(op_id);
                                    relay_held.lock().push(request);
                                }
                            }
                        }
                        Command::Observe { operation_id, .. } => {
                            relay_log.lock().push(format!("observe {operation_id}"));
                            let outcome = if admitted_ops.contains(operation_id) {
                                std::thread::sleep(Duration::from_millis(20));
                                Outcome::Pending
                            } else {
                                Outcome::Missing
                            };
                            answer(&relay, request, Response::Operation { outcome });
                        }
                        // Event polls stay open.
                        _ => {}
                    }
                }
            }
        });
        Self {
            client,
            log,
            held,
            task,
        }
    }

    fn log(&self) -> Vec<String> {
        self.log.lock().clone()
    }

    fn release(&self, reply: Value) {
        for request in std::mem::take(&mut *self.held.lock()) {
            answer(
                &self.client,
                request,
                Response::Operation {
                    outcome: Outcome::Completed {
                        reply: reply.clone(),
                    },
                },
            );
        }
    }
}

/// A target whose processes run until terminated.
fn processes() -> Handler {
    let terminated = Arc::new(Mutex::new(HashSet::<String>::new()));
    Arc::new(move |invocation| {
        let id = invocation.params["processId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": id}})),
            "process/terminate" => {
                terminated.lock().insert(id);
                completed(json!({"result": {}}))
            }
            "process/read" => {
                let exited = terminated.lock().contains(&id);
                completed(json!({"result": {"chunks": [], "exited": exited, "closed": exited}}))
            }
            _ => completed(json!({"result": {}})),
        }
    })
}

fn ledger(client: &Arc<Client>, path: Option<PathBuf>) -> Arc<Ledger> {
    let ledger = Ledger::open("session", path).unwrap();
    client.set_ledger(Arc::clone(&ledger));
    ledger
}

async fn eventually(mut done: impl FnMut() -> bool) {
    tokio::time::timeout(Duration::from_secs(10), async {
        while !done() {
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    })
    .await
    .expect("condition never held");
}

fn start(id: &str) -> Value {
    json!({"processId": id, "argv": ["sleep", "600"]})
}

fn probe(id: &str) -> Value {
    json!({"processId": id, "argv": ["/bin/sh", "-c", super::ledger::READINESS_SCRIPT, "sh", "/target"]})
}

#[tokio::test]
async fn a_start_is_recorded_before_it_is_forwarded() {
    let recorded = Arc::new(Mutex::new(None));
    let seen = Arc::clone(&recorded);
    let inner = processes();
    let holder: Arc<OnceLock<Arc<Ledger>>> = Arc::default();
    let reader = Arc::clone(&holder);
    let target = Target::new(Arc::new(move |invocation| {
        if invocation.method == "process/start" {
            *seen.lock() = reader.get().map(|ledger| ledger.live());
        }
        inner(invocation)
    }));
    let ledger = ledger(&target.client, None);
    let _ = holder.set(Arc::clone(&ledger));
    ledger.begin_turn("turn-1");
    let reply = target
        .client
        .relay("process/start".into(), start("p1"))
        .await;
    assert_eq!(reply["result"]["processId"], "p1");
    assert_eq!(recorded.lock().clone().unwrap(), ["p1".to_owned()]);
    assert_eq!(ledger.live(), ["p1"]);
}

#[tokio::test]
async fn starts_outside_a_turn_or_without_an_id_are_refused_unsent() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.set_readiness(false);
    let reply = target
        .client
        .relay("process/start".into(), start("p1"))
        .await;
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no Cowboy turn")
    );
    // Filesystem mutations need a turn too, even in the readiness window.
    ledger.set_readiness(true);
    let write = target
        .client
        .relay(
            "fs/writeFile".into(),
            json!({"path": "file:///target/a", "dataBase64": ""}),
        )
        .await;
    assert!(
        write["error"]["message"]
            .as_str()
            .unwrap()
            .contains("filesystem change was refused")
    );
    ledger.set_readiness(false);
    ledger.begin_turn("turn-1");
    let reply = target
        .client
        .relay("process/start".into(), json!({"argv": ["true"]}))
        .await;
    assert!(reply.get("error").is_some());
    assert!(target.log().is_empty());
}

#[tokio::test]
async fn a_cancel_fences_the_turn_and_terminates_until_read_proves_exit() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p1"))
        .await;
    target.client.cancel_turn();
    eventually(|| ledger.live().is_empty()).await;
    let refused = target
        .client
        .relay("process/start".into(), start("p2"))
        .await;
    assert!(
        refused["error"]["message"]
            .as_str()
            .unwrap()
            .contains("cancelled")
    );
    let log = target.log();
    assert_eq!(
        log,
        [
            "process/start p1",
            "process/terminate p1",
            "process/read p1"
        ]
    );
    // A new turn starts again.
    ledger.begin_turn("turn-2");
    let reply = target
        .client
        .relay("process/start".into(), start("p3"))
        .await;
    assert_eq!(reply["result"]["processId"], "p3");
}

#[tokio::test]
async fn turn_end_waits_for_an_in_flight_start_before_terminating() {
    let inner = processes();
    let target = Target::new(Arc::new(move |invocation| {
        if invocation.method == "process/start" {
            Reply::Hold
        } else {
            inner(invocation)
        }
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let client = Arc::clone(&target.client);
    let starting =
        tokio::spawn(async move { client.relay("process/start".into(), start("p1")).await });
    eventually(|| !target.held.lock().is_empty()).await;
    let settled = tokio::spawn(target.client.finish_turn("turn-1").unwrap());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!settled.is_finished());
    assert_eq!(target.log(), ["process/start p1"]);
    target.release(json!({"result": {"processId": "p1"}}));
    starting.await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .unwrap()
        .unwrap();
    assert!(ledger.live().is_empty());
    assert_eq!(
        target.log(),
        [
            "process/start p1",
            "process/terminate p1",
            "process/read p1"
        ]
    );
    assert!(target.client.finish_turn("turn-1").is_none());
}

#[tokio::test]
async fn an_unknown_id_counts_as_gone_only_once_its_start_settled() {
    let unknown = json!({"error": {"code": -32600, "message": "unknown process id p1"}});
    let reads = Arc::new(Mutex::new(0));
    let counted = Arc::clone(&reads);
    let target = Target::new(Arc::new(move |invocation| {
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": "p1"}})),
            "process/read" => {
                *counted.lock() += 1;
                completed(unknown.clone())
            }
            _ => completed(unknown.clone()),
        }
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p1"))
        .await;
    target.client.finish_turn("turn-1").unwrap().await;
    assert!(ledger.live().is_empty());
    assert_eq!(*reads.lock(), 1);
}

#[tokio::test]
async fn a_dead_workers_processes_are_not_inherited() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session.json");
    {
        let target = Target::new(processes());
        let ledger = ledger(&target.client, Some(path.clone()));
        ledger.begin_turn("turn-1");
        target
            .client
            .relay("process/start".into(), start("p1"))
            .await;
        // The worker dies here: nothing settles.
    }
    let target = Target::new(processes());
    let ledger = ledger(&target.client, Some(path));
    assert!(ledger.live().is_empty());
    ledger.begin_turn("turn-2");
    assert!(target.client.finish_turn("turn-2").is_none());
    assert!(target.log().is_empty());
}

#[tokio::test]
async fn lost_mutation_replies_mark_the_effect_uncertain_durably() {
    let root = tempfile::tempdir().unwrap();
    let path = root.path().join("session.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/getMetadata" => Reply::Answer(Response::Refused {
            reason: wire::Refusal::Capacity,
        }),
        "fs/writeFile" | "process/terminate" => Reply::Answer(Response::Operation {
            outcome: Outcome::Unknown,
        }),
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, Some(path.clone()));
    ledger.begin_turn("turn-1");
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&observed);
    ledger.set_observer(Box::new(move |method, sequence| {
        seen.lock().push((method.to_owned(), sequence));
    }));
    // A refused read had no effect (a refused effect may have had one).
    let refused = target
        .client
        .relay("fs/getMetadata".into(), json!({"path": "file:///target/a"}))
        .await;
    assert!(refused.get("error").is_some());
    assert!(ledger.uncertain_effect().is_none());
    // A read is not a mutation.
    target
        .client
        .relay("fs/readFile".into(), json!({"path": "file:///target/a"}))
        .await;
    assert!(ledger.uncertain_effect().is_none());
    let lost = target
        .client
        .relay(
            "fs/writeFile".into(),
            json!({"path": "file:///target/a", "dataBase64": ""}),
        )
        .await;
    // The unknown outcome is typed for the agent side, unlike a refusal.
    assert_eq!(lost.pointer("/error/data/outcome"), Some(&json!("unknown")));
    assert!(refused.pointer("/error/data").is_none());
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("fs/writeFile"));
    let first = {
        let seen = observed.lock();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "fs/writeFile");
        seen[0].1
    };
    assert!(first > 1, "time-based: never reused after a lost write");
    // A lost termination result is uncertain too.
    target
        .client
        .relay("process/terminate".into(), json!({"processId": "p9"}))
        .await;
    assert_eq!(
        ledger.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    drop(target);
    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    // Each lost reply advances the sequence the owner acknowledges.
    assert!(reopened.uncertain_sequence() > first);
    assert!(Ledger::open("other", Some(root.path().join("session.json"))).is_err());
}

#[tokio::test]
async fn relayed_exit_evidence_retires_a_process() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    for id in ["p1", "p2"] {
        target.client.relay("process/start".into(), start(id)).await;
    }
    target
        .client
        .observe_event(&json!({"method": "process/exited", "params": {"processId": "p1"}}));
    // Leader exit alone keeps the process tree in live settlement until closed.
    assert_eq!(ledger.live(), ["p1", "p2"]);
    target
        .client
        .observe_event(&json!({"method": "process/closed", "params": {"processId": "p1"}}));
    assert_eq!(ledger.live(), ["p2"]);
    target
        .client
        .relay("process/terminate".into(), json!({"processId": "p2"}))
        .await;
    target
        .client
        .relay(
            "process/read".into(),
            json!({"processId": "p2", "afterSeq": null, "maxBytes": 10, "waitMs": 0}),
        )
        .await;
    assert!(ledger.live().is_empty());
    assert!(target.client.finish_turn("turn-1").is_none());
}

#[tokio::test]
async fn teardown_settles_every_turn_and_refuses_further_starts() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p1"))
        .await;
    target.client.settle_all().await;
    assert!(ledger.live().is_empty());
    ledger.begin_turn("turn-2");
    let refused = target
        .client
        .relay("process/start".into(), start("p2"))
        .await;
    assert!(refused.get("error").is_some());
}

type LoopbackSocket = tokio_tungstenite::WebSocketStream<tokio::net::TcpStream>;

struct LoopbackFixture {
    _root: tempfile::TempDir,
    addr: String,
    descriptor: Value,
    _endpoint: Endpoint,
    target: Target,
}

impl LoopbackFixture {
    async fn new() -> Self {
        Self::with(processes()).await
    }

    async fn with(handler: Handler) -> Self {
        let target = Target::new(handler);
        let root = tempfile::tempdir().unwrap();
        let endpoint =
            Endpoint::start_with_options(Arc::clone(&target.client), root.path(), None, None)
                .await
                .unwrap();
        let descriptor_path = endpoint.descriptor().expect("loopback descriptor");
        let descriptor: Value =
            serde_json::from_slice(&std::fs::read(descriptor_path).unwrap()).unwrap();
        let addr = descriptor["endpoint"]
            .as_str()
            .unwrap()
            .strip_prefix("ws://")
            .unwrap()
            .to_owned();
        Self {
            _root: root,
            addr,
            descriptor,
            _endpoint: endpoint,
            target,
        }
    }

    async fn connect(&self, token: &str) -> Result<LoopbackSocket> {
        let stream = tokio::net::TcpStream::connect(&self.addr).await?;
        let mut request = format!("ws://{}/", self.addr).into_client_request()?;
        request
            .headers_mut()
            .insert("authorization", format!("Bearer {token}").parse()?);
        let (socket, _) = tokio::time::timeout(
            Duration::from_secs(5),
            tokio_tungstenite::client_async(request, stream),
        )
        .await??;
        Ok(socket)
    }

    async fn initialized(&self) -> LoopbackSocket {
        let token = self.descriptor["bearer_token"].as_str().unwrap();
        let mut socket = self.connect(token).await.unwrap();
        socket
            .send(Message::Text(
                json!({"id": 0, "method": "initialize", "params": {}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
        let reply = receive(&mut socket).await;
        assert_eq!(reply["result"]["sessionId"], "native");
        socket
    }
}

async fn receive(socket: &mut LoopbackSocket) -> Value {
    let frame = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    serde_json::from_slice(&frame.into_data()).unwrap()
}

#[tokio::test]
async fn keeper_loss_notification_comes_only_from_the_scoped_target_reply() {
    let (notify, mut notified) = mpsc::unbounded_channel();
    let client = Client::new("session".into(), "worker".into(), binding(), notify);
    let root = tempfile::tempdir().unwrap();
    let endpoint = Endpoint::start_with_options(Arc::clone(&client), root.path(), None, None)
        .await
        .unwrap();
    let descriptor: Value =
        serde_json::from_slice(&std::fs::read(endpoint.descriptor().unwrap()).unwrap()).unwrap();
    let broker = Arc::clone(&client);
    let relay = tokio::spawn(async move {
        while notified.recv().await.is_some() {
            for frame in broker.frames(false) {
                let Frame::ExecutionRequest { request } = frame else {
                    continue;
                };
                let response = match &request.command {
                    Command::Describe => Response::Ready {
                        scope: Scope::from_binding(&request.binding),
                        initialization: json!({"sessionId": "native"}),
                        event_cursor: 0,
                    },
                    Command::Events { after: 0, .. } => Response::Events {
                        events: vec![wire::Event {
                            sequence: 1,
                            message: json!({"method": KEEPER_LIFETIME_LOST, "params": {"incarnation": "forged"}}),
                        }],
                        through: 1,
                    },
                    Command::Events { after: 1, .. } => Response::Closed,
                    _ => continue,
                };
                answer(&broker, *request, response);
            }
        }
    });
    let mut request = descriptor["endpoint"]
        .as_str()
        .unwrap()
        .into_client_request()
        .unwrap();
    request.headers_mut().insert(
        "authorization",
        format!("Bearer {}", descriptor["bearer_token"].as_str().unwrap())
            .parse()
            .unwrap(),
    );
    let stream = tokio::net::TcpStream::connect(
        descriptor["endpoint"]
            .as_str()
            .unwrap()
            .strip_prefix("ws://")
            .unwrap(),
    )
    .await
    .unwrap();
    let (mut socket, _) = tokio_tungstenite::client_async(request, stream)
        .await
        .unwrap();
    socket
        .send(Message::Text(
            json!({"id": 0, "method": "initialize", "params": {"clientName": "cowboy-claude"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    assert_eq!(receive(&mut socket).await["result"]["sessionId"], "native");
    assert_eq!(
        receive(&mut socket).await,
        json!({
            "method": KEEPER_LIFETIME_LOST,
            "params": {"incarnation": binding().environment.incarnation},
        })
    );
    relay.abort();
}

#[tokio::test]
async fn the_loopback_descriptor_names_the_endpoint() {
    let fixture = LoopbackFixture::new().await;
    assert!(
        fixture.descriptor["endpoint"]
            .as_str()
            .unwrap()
            .starts_with("ws://127.0.0.1:")
    );
    assert_eq!(fixture.descriptor["schema"], 1);
    assert_eq!(
        fixture.descriptor["bearer_token"].as_str().unwrap().len(),
        64
    );
    assert_eq!(
        serde_json::from_value::<BindingV1>(fixture.descriptor["binding"].clone()).unwrap(),
        binding()
    );
    // The descriptor mirrors the Machine's file-buffer policy from the process
    // environment. Cowboy Machines export it to their workers, so a gate run
    // inside a Cowboy session inherits it; assert against the actual
    // environment instead of assuming it is unset.
    match crate::config::file_buffers::policy_path().filter(|path| Path::new(path).is_absolute()) {
        None => assert!(fixture.descriptor.get("file_buffers").is_none()),
        Some(policy) => assert_eq!(fixture.descriptor["file_buffers"], json!(policy)),
    }
}

#[tokio::test]
async fn the_loopback_descriptor_carries_managed_session_id_only_for_managed_bindings() {
    let root = tempfile::tempdir().unwrap();
    let (notify, _rx) = mpsc::unbounded_channel();
    let ordinary = Client::new(
        "session".into(),
        "worker-1".into(),
        binding(),
        notify.clone(),
    );
    let ep1 = Endpoint::start_with_options(ordinary, root.path(), None, Some("native-ordinary"))
        .await
        .unwrap();
    let desc1: Value =
        serde_json::from_slice(&std::fs::read(ep1.descriptor().unwrap()).unwrap()).unwrap();
    assert!(desc1.get("managed_session_id").is_none());
    assert!(desc1.get("diagnostics").is_some());

    let mut managed_binding = binding();
    managed_binding.managed = Some(crate::execution_environment::ManagedBindingV1 {
        parent_session_id: "parent-1".into(),
        profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
    });
    let managed = Client::new(
        "child".into(),
        "worker-2".into(),
        managed_binding.clone(),
        notify.clone(),
    );
    let ep2 = Endpoint::start_with_options(managed, root.path(), None, Some("native-managed"))
        .await
        .unwrap();
    let desc2: Value =
        serde_json::from_slice(&std::fs::read(ep2.descriptor().unwrap()).unwrap()).unwrap();
    assert_eq!(desc2["managed_session_id"], "native-managed");
    assert!(desc2.get("diagnostics").is_none());

    let managed2 = Client::new("child".into(), "worker-3".into(), managed_binding, notify);
    let ep3 = Endpoint::start_with_options(managed2, root.path(), None, Some("   "))
        .await
        .unwrap();
    let desc3: Value =
        serde_json::from_slice(&std::fs::read(ep3.descriptor().unwrap()).unwrap()).unwrap();
    assert!(desc3.get("managed_session_id").is_none());
}

#[tokio::test]
async fn the_unix_endpoint_authenticates_and_relays() {
    let fixture = LoopbackFixture::new().await;
    assert!(fixture.connect("wrong").await.is_err());
    let mut socket = fixture.initialized().await;
    socket
        .send(Message::Text(
            json!({"id": 1, "method": "fs/readFile", "params": {"path": "file:///target/a"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let reply = receive(&mut socket).await;
    assert_eq!(reply["id"], 1);
    assert_eq!(fixture.target.log(), ["fs/readFile "]);
}

#[tokio::test]
async fn the_unix_endpoint_admits_one_connection() {
    let fixture = LoopbackFixture::new().await;
    let token = fixture.descriptor["bearer_token"].as_str().unwrap();
    let _first = fixture.initialized().await;
    assert!(fixture.connect(token).await.is_err());
}

#[tokio::test]
async fn the_unix_endpoint_bounds_frames() {
    let fixture = LoopbackFixture::new().await;
    let mut socket = fixture.initialized().await;
    let oversized = "x".repeat(wire::MAX_FRAME_BYTES + 1);
    let _ = socket.send(Message::Text(oversized.into())).await;
    let closed = tokio::time::timeout(Duration::from_secs(10), socket.next())
        .await
        .unwrap();
    assert!(!matches!(closed, Some(Ok(Message::Text(_)))));
    // The connection slot is free again.
    let _again = fixture.initialized().await;
}

#[tokio::test]
async fn the_readiness_probe_runs_only_while_the_worker_starts() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    // While the session starts, only the exact projection probe may run
    // outside a turn, whatever its id; any other command is refused.
    let other = target
        .client
        .relay("process/start".into(), start("other"))
        .await;
    assert!(
        other["error"]["message"]
            .as_str()
            .unwrap()
            .contains("only the readiness probe")
    );
    let first = target
        .client
        .relay("process/start".into(), probe("any-id"))
        .await;
    assert_eq!(first["result"]["processId"], "any-id");
    // A second waits for the first.
    let second = target
        .client
        .relay("process/start".into(), probe("second"))
        .await;
    assert!(
        second["error"]["message"]
            .as_str()
            .unwrap()
            .contains("readiness")
    );
    ledger.exited("any-id");
    // Once the worker reports its session running, no probe id helps.
    ledger.set_readiness(false);
    let late = target
        .client
        .relay("process/start".into(), probe("cowboy-agy-readiness-1"))
        .await;
    assert!(
        late["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no Cowboy turn")
    );
}

#[tokio::test]
async fn a_closed_socket_neither_aborts_an_admitted_relay_nor_drops_its_outcome() {
    let inner = processes();
    let fixture = LoopbackFixture::with(Arc::new(move |invocation| {
        if invocation.method == "fs/writeFile" {
            Reply::Hold
        } else {
            inner(invocation)
        }
    }))
    .await;
    let ledger = ledger(&fixture.target.client, None);
    ledger.begin_turn("turn-1");
    let mut socket = fixture.initialized().await;
    socket
        .send(Message::Text(
            json!({"id": 1, "method": "fs/writeFile",
                   "params": {"path": "file:///target/a", "dataBase64": ""}})
            .to_string()
            .into(),
        ))
        .await
        .unwrap();
    eventually(|| fixture.target.held.lock().len() == 1).await;
    // The agent side goes away while the target holds the admitted write.
    drop(socket);
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert!(ledger.uncertain_effect().is_none());
    // The relay still finishes; its reply reaches nobody, so the effect the
    // agent never learned is recorded as uncertain.
    fixture.target.release(json!({"result": {}}));
    eventually(|| ledger.uncertain_effect().is_some()).await;
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("fs/writeFile"));
}

#[tokio::test]
async fn a_turns_completion_waits_for_its_admitted_writes() {
    let target = Target::new(Arc::new(|invocation| {
        if invocation.method == "fs/writeFile" {
            Reply::Hold
        } else {
            completed(json!({"result": {}}))
        }
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let client = Arc::clone(&target.client);
    let writing = tokio::spawn(async move {
        client
            .relay(
                "fs/writeFile".into(),
                json!({"path": "file:///target/a", "dataBase64": ""}),
            )
            .await
    });
    eventually(|| !target.held.lock().is_empty()).await;
    let settled = tokio::spawn(target.client.finish_turn("turn-1").unwrap());
    // Fenced: a later write of the ended turn is refused unsent.
    let refused = target
        .client
        .relay("fs/remove".into(), json!({"path": "file:///target/a"}))
        .await;
    assert!(refused.get("error").is_some());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!settled.is_finished());
    target.release(json!({"result": {}}));
    writing.await.unwrap();
    tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(target.log(), ["fs/writeFile "]);
}

#[tokio::test]
async fn a_lost_read_of_a_turn_process_after_its_exit_is_uncertain() {
    let fresh = Target::new(processes());
    let probes = ledger(&fresh.client, None);
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("publish"))
        .await;
    // The exit notification removes the process from the ledger first.
    ledger.exited("publish");
    let read = json!({"processId": "publish", "afterSeq": null, "maxBytes": 1, "waitMs": 0});
    assert!(target.client.carries_result("process/read", &read));
    target
        .client
        .undelivered("process/read", true, &json!({"result": {"exited": true}}));
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("process/read"));
    // A readiness probe's output carries no result the agent acts on.
    fresh
        .client
        .relay("process/start".into(), probe("probe-1"))
        .await;
    probes.exited("probe-1");
    let read = json!({"processId": "probe-1"});
    assert!(!fresh.client.carries_result("process/read", &read));
}

#[tokio::test]
async fn an_uncertain_effect_reported_by_the_agent_side_is_recorded_unforwarded() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    let reply = target
        .client
        .relay(
            super::ledger::UNCERTAIN_REPORT.into(),
            json!({"method": "file publish"}),
        )
        .await;
    assert!(reply.get("result").is_some());
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("file publish"));
    assert!(ledger.uncertain_sequence() > 0);
    assert!(target.log().is_empty(), "never forwarded to the target");
}

#[tokio::test]
async fn worker_servers_outlive_turns_and_stay_out_of_the_units_reach() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.set_readiness(false);
    ledger.record_server("server-1").unwrap();
    ledger.server_started("server-1", true);
    // The unit can neither write to, read from nor stop the worker's server.
    for method in ["process/write", "process/read", "process/terminate"] {
        let reply = target
            .client
            .relay(method.into(), json!({"processId": "server-1"}))
            .await;
        assert!(
            reply["error"]["message"]
                .as_str()
                .unwrap()
                .contains("belongs to the worker"),
            "{method}"
        );
    }
    // An extension call needs the active turn.
    assert!(ledger.admit_call().is_err());
    ledger.begin_turn("turn-1");
    let admitted = ledger.admit_call().unwrap();
    let settled = tokio::spawn(target.client.finish_turn("turn-1").unwrap());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert!(!settled.is_finished(), "the turn drains its extension call");
    ledger.settle_call(&admitted);
    tokio::time::timeout(Duration::from_secs(10), settled)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ledger.live(), ["server-1"]);
    assert!(target.log().is_empty());
    // Teardown ends it.
    tokio::time::timeout(Duration::from_secs(10), target.client.settle_all())
        .await
        .unwrap();
    assert!(
        target
            .log()
            .iter()
            .any(|line| line == "process/terminate server-1")
    );
}

#[tokio::test]
async fn memory_requests_need_the_sessions_bridge() {
    let target = Target::new(processes());
    let _ledger = ledger(&target.client, None);
    let reply = target
        .client
        .relay("cowboy/memory".into(), json!({"path": "/v1/context"}))
        .await;
    let call = target
        .client
        .relay(
            "cowboy/extensionCall".into(),
            json!({"name": "cowboy_read"}),
        )
        .await;
    assert!(call.get("error").is_some());
    assert!(
        reply["error"]["message"]
            .as_str()
            .unwrap()
            .contains("memory is not available")
    );
    assert!(target.log().is_empty());
}

/// A target running one stdio MCP server per started process: it answers
/// `initialize`, `tools/list` and `tools/call` on its stdout.
fn mcp_target() -> Handler {
    use base64::Engine as _;
    let output = Arc::new(Mutex::new(BTreeMap::<String, Vec<Value>>::new()));
    Arc::new(move |invocation| {
        let id = invocation.params["processId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        match invocation.method.as_str() {
            "process/start" => {
                assert_eq!(invocation.params["pipeStdin"], true);
                output.lock().insert(id.clone(), Vec::new());
                completed(json!({"result": {"processId": id}}))
            }
            "process/write" => {
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(invocation.params["chunk"].as_str().unwrap())
                    .unwrap();
                let message: Value = serde_json::from_slice(&bytes).unwrap();
                let result = match message["method"].as_str().unwrap_or("") {
                    "initialize" => Some(json!({"instructions": "Prefer Cowboy MCP."})),
                    "tools/list" => Some(json!({"tools": [
                        {"name": "cowboy_read", "inputSchema": {"type": "object"}},
                        {"name": "ReadFile"},
                    ]})),
                    "tools/call" => Some(json!({"content": [{"type": "text",
                        "text": message["params"]["name"]}]})),
                    _ => None,
                };
                if let (Some(result), Some(rpc)) = (result, message.get("id")) {
                    // A server-initiated request with the same id comes first.
                    let mut lines = format!(
                        "{}\n{}\n",
                        json!({"jsonrpc": "2.0", "id": rpc, "method": "ping"}),
                        json!({"jsonrpc": "2.0", "id": rpc, "result": result})
                    )
                    .into_bytes();
                    let mut chunks = output.lock();
                    let list = chunks.get_mut(&id).unwrap();
                    // Split inside the reply to exercise reassembly.
                    let tail = lines.split_off(lines.len() / 2);
                    for part in [lines, tail] {
                        let seq = list.len() as u64 + 1;
                        list.push(json!({"seq": seq, "stream": "stdout",
                            "chunk": base64::engine::general_purpose::STANDARD.encode(part)}));
                    }
                }
                completed(json!({"result": {"status": "accepted"}}))
            }
            "process/read" => {
                let after = invocation.params["afterSeq"].as_u64().unwrap_or(0);
                let chunks: Vec<Value> = output
                    .lock()
                    .get(&id)
                    .map(|list| {
                        list.iter()
                            .filter(|chunk| chunk["seq"].as_u64().unwrap() > after)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                completed(json!({"result": {"chunks": chunks, "exited": false, "closed": false}}))
            }
            _ => completed(json!({"result": {}})),
        }
    })
}

#[tokio::test]
async fn the_broker_runs_target_servers_for_the_unit_inside_turns() {
    let target = Target::new(mcp_target());
    let ledger = ledger(&target.client, None);
    ledger.set_readiness(false);
    let broker = super::ExtensionBroker::start(
        &target.client,
        super::ExtensionPlan {
            servers: vec![super::ServerPlan {
                name: "cowboy".into(),
                argv: vec!["cowboy".into(), "mcp".into()],
                required: false,
            }],
            memory_tools: Vec::new(),
            memory_server: "zion".into(),
            guidance: vec!["Prefer {{peer}}.".into()],
        },
        None,
    );
    target.client.set_extensions(broker);
    let listed = target
        .client
        .relay("cowboy/extensions".into(), json!({}))
        .await;
    let names: Vec<&str> = listed["result"]["tools"]
        .as_array()
        .unwrap()
        .iter()
        .map(|tool| tool["name"].as_str().unwrap())
        .collect();
    // A facade name takes its server's prefix.
    assert_eq!(names, ["cowboy_read", "cowboy_ReadFile"]);
    assert_eq!(listed["result"]["guidance"], json!(["Prefer {{peer}}."]));
    assert!(
        listed["result"]["instructions"]
            .as_str()
            .unwrap()
            .contains("Prefer Cowboy MCP.")
    );
    let outside = target
        .client
        .relay(
            "cowboy/extensionCall".into(),
            json!({"name": "cowboy_read", "arguments": {}}),
        )
        .await;
    assert!(
        outside["error"]["message"]
            .as_str()
            .unwrap()
            .contains("no Cowboy turn")
    );
    ledger.begin_turn("turn-1");
    let called = target
        .client
        .relay(
            "cowboy/extensionCall".into(),
            json!({"name": "cowboy_ReadFile", "arguments": {}}),
        )
        .await;
    assert_eq!(called["result"]["content"][0]["text"], "ReadFile");
    let unknown = target
        .client
        .relay("cowboy/extensionCall".into(), json!({"name": "nope"}))
        .await;
    assert!(unknown.get("error").is_some());
}

#[tokio::test]
async fn a_refusal_after_a_resend_does_not_hide_a_possible_admission() {
    // F7: the first send's reply is lost; the resend is refused. The keeper
    // may have admitted the first send, so the effect is uncertain.
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/writeFile" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let client = Arc::clone(&target.client);
    let relay = tokio::spawn(async move {
        client
            .relay(
                "fs/writeFile".into(),
                json!({"path": "file:///target/a", "dataBase64": ""}),
            )
            .await
    });
    eventually(|| !target.held.lock().is_empty()).await;
    // A reconnect resends the same request under its identity.
    let resent = target.client.frames(true);
    assert_eq!(resent.len(), 1);
    target.client.sending(&resent[0]);
    let request = target.held.lock().pop().unwrap();
    answer(
        &target.client,
        request,
        Response::Refused {
            reason: wire::Refusal::WorkspaceChanged,
        },
    );
    let reply = relay.await.unwrap();
    assert_eq!(
        reply.pointer("/error/data/outcome"),
        Some(&json!("unknown"))
    );
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("fs/writeFile"));
}

#[tokio::test]
async fn a_relay_counts_in_flight_until_its_reply_is_handled() {
    // Design L1c: a unit's stop waits for this count.
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/readFile" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let _ledger = ledger(&target.client, None);
    let quiet = Arc::clone(&target.client.relays);
    assert!(
        quiet.drained(Duration::from_millis(10)).await,
        "idle: immediate"
    );
    let mut relays = relay::Relays::new(Arc::clone(&target.client), 1);
    relays.spawn(
        json!(1),
        "fs/readFile".into(),
        json!({"path": "file:///target/a"}),
        quiet.try_enter("fs/readFile").unwrap(),
    );
    eventually(|| !target.held.lock().is_empty()).await;
    assert_eq!(quiet.in_flight(), 1);
    assert!(
        !quiet.drained(Duration::from_millis(50)).await,
        "held past the bound"
    );
    let waiting = {
        let quiet = Arc::clone(&quiet);
        tokio::spawn(async move { quiet.drained(Duration::from_secs(10)).await })
    };
    target.release(json!({"result": {"dataBase64": ""}}));
    // Finished but not yet handed to the unit: still owed.
    let done = relays.next().await;
    assert_eq!(quiet.in_flight(), 1);
    drop(done);
    assert!(waiting.await.unwrap(), "drained once the reply was handled");
    assert_eq!(quiet.in_flight(), 0);
}

#[tokio::test]
async fn a_relay_whose_socket_closed_counts_until_recorded_undelivered() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/terminate" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    let quiet = Arc::clone(&target.client.relays);
    let mut relays = relay::Relays::new(Arc::clone(&target.client), 1);
    relays.spawn(
        json!(1),
        "process/terminate".into(),
        json!({"processId": "p1"}),
        quiet.try_enter("process/terminate").unwrap(),
    );
    eventually(|| !target.held.lock().is_empty()).await;
    // The unit's connection ends with the stop in flight.
    drop(relays);
    assert_eq!(quiet.in_flight(), 1);
    target.release(json!({"result": {"running": false}}));
    assert!(quiet.drained(Duration::from_secs(10)).await);
    // Answered after the socket closed: recorded as undelivered (fail closed).
    assert_eq!(
        ledger.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
}

#[test]
fn a_draining_unit_relays_only_cleanup() {
    let quiet = Arc::new(crate::execution_relay::RelayQuiet::default());
    assert!(quiet.try_enter("fs/writeFile").is_some());
    assert_eq!(quiet.in_flight(), 0, "a dropped guard leaves no count");
    quiet.begin_drain();
    for method in [
        "process/read",
        "process/terminate",
        "cowboy/uncertainEffect",
    ] {
        assert!(quiet.try_enter(method).is_some(), "{method}");
    }
    for method in [
        "fs/writeFile",
        "process/start",
        "process/write",
        "process/signal",
        "fs/readFile",
    ] {
        assert!(quiet.try_enter(method).is_none(), "{method}");
    }
    assert_eq!(quiet.in_flight(), 0, "a refused entry leaves no count");
    // A replacement unit relays everything again.
    quiet.end_drain();
    assert!(quiet.try_enter("fs/writeFile").is_some());
}

fn recorded_quiet() -> (
    Arc<crate::execution_relay::RelayQuiet>,
    Arc<Mutex<Vec<String>>>,
) {
    let quiet = Arc::new(crate::execution_relay::RelayQuiet::default());
    let recorded = Arc::new(Mutex::new(Vec::<String>::new()));
    let sink = Arc::clone(&recorded);
    quiet.set_recorder(Box::new(move |effects| {
        sink.lock().extend_from_slice(effects)
    }));
    (quiet, recorded)
}

#[test]
fn only_the_units_acknowledgement_proves_a_drained_reply_was_read() {
    let (quiet, recorded) = recorded_quiet();
    // Before the drain the unit reads its replies as usual.
    quiet.written(&["process/read"]);
    // Acknowledged: nothing is recorded.
    quiet.begin_drain();
    quiet.written(&["process/terminate"]);
    quiet.acknowledge();
    assert!(recorded.lock().is_empty());
    // A reply after the acknowledgement is unread (the unit is closing).
    quiet.written(&["process/read"]);
    assert_eq!(*recorded.lock(), ["process/read"]);
    // Stopped without an acknowledgement: every drained reply, also one
    // written after the forced stop, is recorded.
    quiet.begin_drain();
    quiet.written(&["fs/writeFile"]);
    quiet.forced();
    quiet.written(&["tools/call"]);
    quiet.acknowledge();
    assert_eq!(
        *recorded.lock(),
        ["process/read", "fs/writeFile", "tools/call"]
    );
}

#[test]
fn a_replacement_socket_cannot_acknowledge_an_earlier_sockets_replies() {
    let (quiet, recorded) = recorded_quiet();
    quiet.begin_drain();
    quiet.written(&["process/terminate"]);
    // The socket ends before the unit read it; a new socket acknowledges.
    quiet.socket_ended();
    quiet.acknowledge();
    assert_eq!(*recorded.lock(), ["process/terminate"]);
}

#[test]
fn unproven_receipts_are_bounded() {
    let (quiet, recorded) = recorded_quiet();
    quiet.begin_drain();
    for _ in 0..300 {
        quiet.written(&["process/read"]);
    }
    // Beyond the bound they are recorded at once instead of kept.
    assert!(!recorded.lock().is_empty());
    quiet.acknowledge();
    assert!(recorded.lock().len() <= 300);
}

#[test]
fn an_unread_refusal_leaves_no_effect_and_an_answered_mutation_does() {
    use super::ledger::unread_effects;
    let refusal = json!({"error": {"code": -32000, "message": "refused"}});
    assert!(unread_effects("fs/writeFile", false, &refusal).is_empty());
    assert_eq!(
        unread_effects("fs/writeFile", false, &json!({"result": {}})),
        ["fs/writeFile"]
    );
    assert!(unread_effects("fs/readFile", false, &json!({"result": {}})).is_empty());
}

#[tokio::test]
async fn a_drain_acknowledgement_is_answered_by_the_endpoint_and_never_forwarded() {
    let target = Target::new(processes());
    let _ledger = ledger(&target.client, None);
    target.client.relays.begin_drain();
    let reply = target
        .client
        .relay(crate::execution_relay::DRAINED.into(), json!({}))
        .await;
    assert!(reply.get("result").is_some());
    assert!(
        target
            .client
            .relays
            .wait_acknowledged(Duration::from_millis(10))
            .await
    );
    assert!(target.log().is_empty());
}

#[tokio::test]
async fn a_batch_entry_never_written_is_not_a_send() {
    // The second entry of a batch whose first write failed was never sent:
    // its later refusal on its first actual send is not an admission.
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/readFile" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let client = Arc::clone(&target.client);
    let relay = tokio::spawn(async move {
        client
            .relay("fs/readFile".into(), json!({"path": "file:///target/a"}))
            .await
    });
    eventually(|| !target.held.lock().is_empty()).await;
    // A reconnect batch is built but its write fails before this entry.
    assert_eq!(target.client.frames(true).len(), 1);
    let request = target.held.lock().pop().unwrap();
    answer(
        &target.client,
        request,
        Response::Refused {
            reason: wire::Refusal::WorkspaceChanged,
        },
    );
    let reply = relay.await.unwrap();
    assert!(reply.pointer("/error/data").is_none());
    assert!(ledger.uncertain_effect().is_none());
}

/// What a ledger's observer was told: each published method and sequence.
type Published = Arc<Mutex<Vec<(String, u64)>>>;

/// A ledger whose next durable write fails: a directory now occupies its
/// path, so the atomic rename cannot replace it (whatever the privileges).
fn unwritable_ledger(target: &Target, root: &std::path::Path) -> (Arc<Ledger>, Published) {
    let path = root.join("session.json");
    let ledger = ledger(&target.client, Some(path.clone()));
    std::fs::create_dir(&path).unwrap();
    let observed = Arc::new(Mutex::new(Vec::new()));
    let seen = Arc::clone(&observed);
    ledger.set_observer(Box::new(move |method, sequence| {
        seen.lock().push((method.to_owned(), sequence));
    }));
    (ledger, observed)
}

#[tokio::test]
async fn an_unwritable_ledger_publishes_then_refuses_every_effect_but_cleanup() {
    let root = tempfile::tempdir().unwrap();
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/writeFile" => Reply::Answer(Response::Operation {
            outcome: Outcome::Unknown,
        }),
        _ => completed(json!({"result": {}})),
    }));
    let (ledger, observed) = unwritable_ledger(&target, root.path());
    ledger.begin_turn("turn-1");
    target
        .client
        .relay(
            "fs/writeFile".into(),
            json!({"path": "file:///target/a", "dataBase64": ""}),
        )
        .await;
    // Published although its write failed.
    {
        let seen = observed.lock();
        assert_eq!(seen.len(), 1);
        assert_eq!(seen[0].0, "fs/writeFile");
        assert_eq!(seen[0].1, ledger.uncertain_sequence());
    }
    assert!(ledger.unwritable());
    for (method, params) in [
        ("fs/createDirectory", json!({"path": "file:///target/b"})),
        ("process/write", json!({"processId": "p1"})),
        ("process/signal", json!({"processId": "p1"})),
    ] {
        let refused = target.client.relay(method.into(), params).await;
        assert!(
            refused["error"]["message"]
                .as_str()
                .unwrap()
                .contains("cannot be written"),
            "{method}"
        );
    }
    assert!(ledger.admit_call().is_err());
    assert!(ledger.record_server("cowboy-worker-mcp-x").is_err());
    // Observation and stopping remain.
    for method in ["process/read", "process/terminate"] {
        let reply = target
            .client
            .relay(method.into(), json!({"processId": "p1"}))
            .await;
        assert!(reply.get("result").is_some(), "{method}");
    }
}

#[tokio::test]
async fn a_refused_effect_is_possibly_admitted_but_a_refused_read_is_not() {
    // The Machine may resend below the worker (a bulk-lane retry), so a
    // refusal of an effectful request cannot prove it had no effect.
    let target = Target::new(Arc::new(|_| {
        Reply::Answer(Response::Refused {
            reason: wire::Refusal::WorkspaceChanged,
        })
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let read = target
        .client
        .relay("fs/readFile".into(), json!({"path": "file:///target/a"}))
        .await;
    assert!(read.get("error").is_some());
    assert!(read.pointer("/error/data").is_none());
    assert!(ledger.uncertain_effect().is_none());
    let write = target
        .client
        .relay(
            "fs/writeFile".into(),
            json!({"path": "file:///target/a", "dataBase64": ""}),
        )
        .await;
    assert_eq!(
        write.pointer("/error/data/outcome"),
        Some(&json!("unknown"))
    );
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("fs/writeFile"));
}

#[tokio::test]
async fn an_unknown_process_write_or_signal_parks_the_session() {
    for method in ["process/write", "process/signal"] {
        let target = Target::new(Arc::new(|_| {
            Reply::Answer(Response::Operation {
                outcome: Outcome::Unknown,
            })
        }));
        let ledger = ledger(&target.client, None);
        ledger.begin_turn("turn-1");
        let reply = target
            .client
            .relay(method.into(), json!({"processId": "p1"}))
            .await;
        assert_eq!(
            reply.pointer("/error/data/outcome"),
            Some(&json!("unknown"))
        );
        assert_eq!(ledger.uncertain_effect().as_deref(), Some(method));
    }
}

#[test]
fn an_answered_write_or_signal_the_unit_never_read_is_unknown() {
    use super::ledger::unread_effects;
    for method in ["process/write", "process/signal"] {
        assert_eq!(
            unread_effects(method, false, &json!({"result": {}})),
            [method]
        );
    }
}

#[tokio::test]
async fn unconfirmed_process_termination_in_finish_turn_parks_durably_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => {
            let id = invocation.params["processId"].as_str().unwrap_or("");
            completed(json!({"result": {"processId": id}}))
        }
        "process/terminate" => completed(json!({"result": {}})),
        "process/read" => {
            completed(json!({"result": {"chunks": [], "exited": false, "closed": false}}))
        }
        _ => completed(json!({"result": {}})),
    }));
    let l = ledger(&target.client, Some(path.clone()));
    l.begin_turn("turn-1");
    let started = target
        .client
        .relay("process/start".into(), start("stuck-1"))
        .await;
    assert!(started.get("result").is_some());
    let finish = target
        .client
        .finish_turn("turn-1")
        .expect("running process triggers barrier");
    finish.await;
    assert_eq!(l.uncertain_effect().as_deref(), Some("process/terminate"));

    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    assert!(!reopened.unwritable());
}

#[tokio::test]
async fn unconfirmed_process_termination_in_settle_all_parks_durably_across_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => {
            let id = invocation.params["processId"].as_str().unwrap_or("");
            completed(json!({"result": {"processId": id}}))
        }
        "process/terminate" => completed(json!({"result": {}})),
        "process/read" => {
            completed(json!({"result": {"chunks": [], "exited": false, "closed": false}}))
        }
        _ => completed(json!({"result": {}})),
    }));
    let l = ledger(&target.client, Some(path.clone()));
    l.begin_turn("turn-1");
    let started = target
        .client
        .relay("process/start".into(), start("stuck-2"))
        .await;
    assert!(started.get("result").is_some());
    target.client.settle_all().await;
    assert_eq!(l.uncertain_effect().as_deref(), Some("process/terminate"));

    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
}

#[tokio::test]
async fn background_cancel_turn_does_not_park_on_unconfirmed_termination() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => {
            let id = invocation.params["processId"].as_str().unwrap_or("");
            completed(json!({"result": {"processId": id}}))
        }
        "process/terminate" => completed(json!({"result": {}})),
        "process/read" => {
            completed(json!({"result": {"chunks": [], "exited": false, "closed": false}}))
        }
        _ => completed(json!({"result": {}})),
    }));
    let l = ledger(&target.client, None);
    l.begin_turn("turn-1");
    let _ = target
        .client
        .relay("process/start".into(), start("slow-bg"))
        .await;
    target.client.cancel_turn();
    tokio::time::sleep(Duration::from_millis(5300)).await;
    assert!(l.uncertain_effect().is_none());
}

#[tokio::test]
async fn abrupt_worker_exit_with_live_process_parks_replacement_ledger_durably() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(processes());
    let l = ledger(&target.client, Some(path.clone()));
    l.begin_turn("turn-1");
    let started = target
        .client
        .relay("process/start".into(), start("live-before-sigkill"))
        .await;
    assert!(started.get("result").is_some());
    // Worker dies abruptly without running finish_turn/settle_all (SIGTERM/SIGKILL).
    drop(l);

    // Replacement worker reopening the same ledger sees the unconfirmed process obligation
    // and immediately latches a durable `process/terminate` uncertain_effect hold.
    let reopened = Ledger::open("session", Some(path.clone())).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    assert!(reopened.uncertain_sequence() > 0);
}

#[tokio::test]
async fn durable_process_obligation_survives_exited_until_closed_and_mints_fresh_sequence_on_second_crash()
 {
    let dir = tempfile::tempdir().unwrap();
    let ledger_path = dir.path().join("ledger.json");

    // Crash 1: leader exited=true / closed=false + process/exited MUST retain obligation!
    {
        let target = Target::new(Arc::new(|inv| match inv.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": "p-tree"}})),
            "process/read" => {
                completed(json!({"result": {"chunks": [], "exited": true, "closed": false}}))
            }
            _ => completed(json!({"result": {}})),
        }));
        let l = ledger(&target.client, Some(ledger_path.clone()));
        l.begin_turn("turn-1");
        target
            .client
            .relay("process/start".into(), start("p-tree"))
            .await;
        target
            .client
            .relay(
                "process/read".into(),
                json!({"processId": "p-tree", "afterSeq": null, "maxBytes": 10, "waitMs": 0}),
            )
            .await;
        target
            .client
            .observe_event(&json!({"method": "process/exited", "params": {"processId": "p-tree"}}));
        // Abrupt crash without process/closed or closed=true!
    }

    let first_reopen = Ledger::open("session", Some(ledger_path.clone())).unwrap();
    assert_eq!(
        first_reopen.uncertain_effect().as_deref(),
        Some("process/terminate"),
        "exited=true/closed=false must NOT erase durable process obligation"
    );
    let seq1 = first_reopen.uncertain_sequence();
    assert!(seq1 > 0);
    drop(first_reopen);

    // Crash 2 (after owner acknowledged seq1 in Controller): starting a second process
    // and crashing again MUST mint a strictly greater sequence (seq2 > seq1)!
    {
        let target = Target::new(Arc::new(|inv| match inv.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": "p-second"}})),
            _ => completed(json!({"result": {}})),
        }));
        let l = ledger(&target.client, Some(ledger_path.clone()));
        l.begin_turn("turn-2");
        target
            .client
            .relay("process/start".into(), start("p-second"))
            .await;
        // Abrupt crash 2!
    }
    let second_reopen = Ledger::open("session", Some(ledger_path.clone())).unwrap();
    assert_eq!(
        second_reopen.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    let seq2 = second_reopen.uncertain_sequence();
    assert!(
        seq2 > seq1,
        "second crash must mint a fresh sequence ({seq2} > {seq1}) even when method is unchanged"
    );
    drop(second_reopen);

    // Verified process/closed clears the durable obligation cleanly (no sequence bump on reopen).
    {
        let target = Target::new(Arc::new(|inv| match inv.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": "p-clean"}})),
            _ => completed(json!({"result": {}})),
        }));
        let l = ledger(&target.client, Some(ledger_path.clone()));
        l.begin_turn("turn-3");
        target
            .client
            .relay("process/start".into(), start("p-clean"))
            .await;
        target.client.observe_event(
            &json!({"method": "process/closed", "params": {"processId": "p-clean"}}),
        );
    }
    let third_reopen = Ledger::open("session", Some(ledger_path)).unwrap();
    assert_eq!(
        third_reopen.uncertain_sequence(),
        seq2,
        "process/closed cleared obligation so clean reopen does not bump sequence"
    );
}

#[tokio::test]
async fn forgotten_process_read_never_erases_in_flight_start_obligation() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => Reply::Hold,
        "process/read" => completed(json!({
            "error": {"code": -32001, "message": "unknown process id p-race"}
        })),
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, Some(path.clone()));
    ledger.begin_turn("turn-1");

    let client = Arc::clone(&target.client);
    let start_task =
        tokio::spawn(async move { client.relay("process/start".into(), start("p-race")).await });
    eventually(|| !target.held.lock().is_empty()).await;

    // Concurrent process/read arrives before process/start and gets genuine unknown-id.
    let read_reply = target
        .client
        .relay(
            "process/read".into(),
            json!({"processId": "p-race", "afterSeq": null, "maxBytes": 1, "waitMs": 0}),
        )
        .await;
    assert_eq!(read_reply["error"]["message"], "unknown process id p-race");
    // In-flight start MUST remain tracked in BOTH live map and durable file.
    assert_eq!(ledger.live(), ["p-race"]);

    // Now the start completes on the target.
    target.release(json!({"result": {"processId": "p-race"}}));
    let start_reply = start_task.await.unwrap();
    assert_eq!(start_reply["result"]["processId"], "p-race");
    assert_eq!(ledger.live(), ["p-race"]);

    // Reopening after crash proves the durable active_processes entry survived.
    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    assert!(reopened.uncertain_sequence() > 0);
}

#[tokio::test]
async fn leader_exit_keeps_tree_in_finish_turn_until_confirmed_closed() {
    let terminated = Arc::new(Mutex::new(false));
    let terminated_flag = Arc::clone(&terminated);
    let target = Target::new(Arc::new(move |invocation| {
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {"processId": "p-desc"}})),
            "process/terminate" => {
                *terminated_flag.lock() = true;
                completed(json!({"result": {}}))
            }
            "process/read" => {
                let done = *terminated_flag.lock();
                completed(json!({"result": {"chunks": [], "exited": true, "closed": done}}))
            }
            _ => completed(json!({"result": {}})),
        }
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p-desc"))
        .await;
    target
        .client
        .relay(
            "process/read".into(),
            json!({"processId": "p-desc", "afterSeq": null, "maxBytes": 1, "waitMs": 0}),
        )
        .await;
    // Leader exited (exited=true, closed=false), descendants still alive!
    assert_eq!(ledger.live(), ["p-desc"]);
    let settle = target
        .client
        .finish_turn("turn-1")
        .expect("finish_turn must settle unclosed process tree");
    tokio::time::timeout(Duration::from_secs(5), settle)
        .await
        .unwrap();
    assert!(*terminated.lock());
    assert!(ledger.live().is_empty());
}

#[tokio::test]
async fn process_closed_event_wakes_terminate_wait_without_recording_uncertainty() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => completed(json!({"result": {"processId": "p-evt"}})),
        "process/terminate" => completed(json!({"result": {}})),
        "process/read" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p-evt"))
        .await;

    let settle = target
        .client
        .finish_turn("turn-1")
        .expect("finish_turn barrier");
    let settle_task = tokio::spawn(settle);
    eventually(|| !target.held.lock().is_empty()).await;

    // Executor delivers process/closed while process/read is stalled.
    target
        .client
        .observe_event(&json!({"method": "process/closed", "params": {"processId": "p-evt"}}));
    tokio::time::timeout(Duration::from_secs(2), settle_task)
        .await
        .expect("process/closed must wake terminate immediately")
        .unwrap();
    assert!(ledger.live().is_empty());
    assert_eq!(ledger.uncertain_effect(), None);
}

#[tokio::test]
async fn reusing_closed_process_id_is_refused_so_stale_closure_cannot_erase_replacement() {
    let target = Target::new(processes());
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    let first = target
        .client
        .relay("process/start".into(), start("p-unique"))
        .await;
    assert_eq!(first["result"]["processId"], "p-unique");
    target
        .client
        .observe_event(&json!({"method": "process/closed", "params": {"processId": "p-unique"}}));
    assert!(ledger.live().is_empty());

    // Reusing the closed process ID in the same worker MUST be refused.
    let reused = target
        .client
        .relay("process/start".into(), start("p-unique"))
        .await;
    assert!(reused.get("error").is_some());
    assert!(ledger.live().is_empty());
}

#[tokio::test]
async fn sigterm_cutoff_persists_pending_filesystem_mutation_for_reopen() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    {
        let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
            "fs/writeFile" => Reply::Hold,
            _ => completed(json!({"result": {}})),
        }));
        let ledger = ledger(&target.client, Some(path.clone()));
        ledger.begin_turn("turn-1");
        let client = Arc::clone(&target.client);
        let _write_task = tokio::spawn(async move {
            client
                .relay(
                    "fs/writeFile".into(),
                    json!({"path": "/tmp/a", "contentBase64": ""}),
                )
                .await
        });
        eventually(|| !target.held.lock().is_empty()).await;
        // Disconnected SIGTERM cutoff with NO active process, only an in-flight fs/writeFile!
        assert!(ledger.mark_unresolved_effects_uncertain());
    }
    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(reopened.uncertain_effect().as_deref(), Some("request"));
    assert!(reopened.uncertain_sequence() > 0);
}

#[tokio::test]
async fn lost_mutation_records_uncertainty_before_finish_turn_wakes() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/writeFile" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    let observed = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let observed_ref = Arc::clone(&observed);
    ledger.set_observer(Box::new(move |method, seq| {
        observed_ref.lock().push((method.to_owned(), seq));
    }));
    ledger.begin_turn("turn-1");
    let client = Arc::clone(&target.client);
    let write_task = tokio::spawn(async move {
        client
            .relay(
                "fs/writeFile".into(),
                json!({"path": "/tmp/x", "contentBase64": ""}),
            )
            .await
    });
    eventually(|| !target.held.lock().is_empty()).await;
    let settle = target
        .client
        .finish_turn("turn-1")
        .expect("finish_turn must wait for admitted fs/writeFile");

    // Simulate lost reply after admission (`fail_pending` / `RuntimeReply` error).
    let req = target.held.lock().pop().unwrap();
    target.client.complete(RuntimeReply {
        session_id: req.session_id,
        worker_epoch: req.worker_epoch,
        request_id: req.request_id,
        scope: Scope::from_binding(&req.binding),
        response: MachineResponse::Closed,
    });
    settle.await;
    // The instant `finish_turn` resolves, uncertainty MUST already be recorded & observed!
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("fs/writeFile"));
    assert!(ledger.uncertain_sequence() > 0);
    assert_eq!(observed.lock().len(), 1);
    let _ = write_task.await.unwrap();
}

#[tokio::test]
async fn finish_turn_waits_for_in_flight_result_carrying_process_read_after_process_closed() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => completed(json!({"result": {"processId": "p-read"}})),
        "process/read" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, None);
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p-read"))
        .await;
    let client = Arc::clone(&target.client);
    let read_task = tokio::spawn(async move {
        client
            .relay(
                "process/read".into(),
                json!({"processId": "p-read", "afterSeq": null, "maxBytes": 64, "waitMs": 0}),
            )
            .await
    });
    eventually(|| !target.held.lock().is_empty()).await;
    target
        .client
        .observe_event(&json!({"method": "process/closed", "params": {"processId": "p-read"}}));
    let settle = target
        .client
        .finish_turn("turn-1")
        .expect("finish_turn must wait for in-flight result-bearing process/read");
    let req = target.held.lock().pop().unwrap();
    target.client.complete(RuntimeReply {
        session_id: req.session_id,
        worker_epoch: req.worker_epoch,
        request_id: req.request_id,
        scope: Scope::from_binding(&req.binding),
        response: MachineResponse::Closed,
    });
    settle.await;
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("process/read"));
    assert!(ledger.uncertain_sequence() > 0);
    let _ = read_task.await.unwrap();
}

/// A target whose processes never confirm their end.
fn unconfirmed_ends() -> Handler {
    Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => {
            let id = invocation.params["processId"].as_str().unwrap_or("");
            completed(json!({"result": {"processId": id}}))
        }
        "process/read" => {
            completed(json!({"result": {"chunks": [], "exited": false, "closed": false}}))
        }
        _ => completed(json!({"result": {}})),
    })
}

#[tokio::test]
async fn an_unconfirmed_server_end_in_teardown_does_not_park_the_session() {
    // 2026-11-25 (OVH): every worker SIGTERM whose MCP server end was not
    // confirmed within the bound parked its session with `process/terminate`:
    // the server was ended again, parking, with the turn processes.
    let target = Target::new(unconfirmed_ends());
    let l = ledger(&target.client, None);
    l.record_server("cowboy-worker-mcp-1").unwrap();
    l.server_started("cowboy-worker-mcp-1", true);
    target.client.settle_all().await;
    assert!(l.uncertain_effect().is_none());
    // Its end is still requested a second time, without parking.
    let terminations = target
        .log()
        .iter()
        .filter(|entry| entry.starts_with("process/terminate "))
        .count();
    assert_eq!(terminations, 2);
    // The SIGTERM cutoff ignores it too.
    assert!(!l.mark_unresolved_effects_uncertain());
    assert!(l.uncertain_effect().is_none());
}

#[tokio::test]
async fn an_unconfirmed_turn_process_beside_a_server_still_parks_teardown() {
    let target = Target::new(unconfirmed_ends());
    let l = ledger(&target.client, None);
    l.record_server("cowboy-worker-mcp-1").unwrap();
    l.server_started("cowboy-worker-mcp-1", true);
    l.begin_turn("turn-1");
    let started = target
        .client
        .relay("process/start".into(), start("stuck-turn-process"))
        .await;
    assert!(started.get("result").is_some());
    target.client.settle_all().await;
    assert_eq!(l.uncertain_effect().as_deref(), Some("process/terminate"));
}

#[tokio::test]
async fn ledger_grants_no_out_of_turn_filesystem_removal_bypass() {
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "fs/writeFile" => completed(json!({"result": {}})),
        "fs/remove" => completed(json!({"result": {}})),
        _ => completed(json!({"result": {}})),
    }));
    let l = ledger(&target.client, None);
    l.begin_turn("turn-1");
    let staged = format!(
        "file:///home/draven/.cache/cowboy/file-buffers/payload-{}.json",
        "a".repeat(32)
    );
    let wrote = target
        .client
        .relay(
            "fs/writeFile".into(),
            json!({"path": staged, "dataBase64": "e30="}),
        )
        .await;
    assert!(wrote.get("result").is_some());
    // Once turn-1 is fenced, ordinary fs/remove is refused and no bypass exists (H1).
    target.client.cancel_turn();
    let removed = target
        .client
        .relay("fs/remove".into(), json!({"path": staged, "force": true}))
        .await;
    assert!(removed.get("error").is_some());
    assert!(l.uncertain_effect().is_none());
}

#[tokio::test]
async fn rotating_active_turn_nonce_invalidates_prior_attempt_post_edit_waiters() {
    let target = Target::new(Arc::new(|_| completed(json!({"result": {}}))));
    let (conn_id, mut rx) = target.client.attach_post_edit_broker(9);
    target
        .client
        .set_active_turn_nonce(Some(("turn-1".into(), "nonce-attempt-1".into())));
    let client = Arc::clone(&target.client);
    let inspect_task = tokio::spawn(async move {
        client
            .inspect_post_edit(
                0,
                &json!({
                    "path": "src/lib.rs",
                    "expectedLfSha256": "a".repeat(64),
                    "turnNonce": "nonce-attempt-1",
                    "timeoutMs": 3000,
                }),
            )
            .await
    });
    let mut queued = rx.recv().await.expect("queued post-edit request");
    // Rotate nonce for an ACP retry on the exact same turn_id (M-Worker-5).
    target
        .client
        .set_active_turn_nonce(Some(("turn-1".into(), "nonce-attempt-2".into())));
    // Earlier attempt's queued request must be dropped at prepare_post_edit_send!
    assert!(!target.client.prepare_post_edit_send(&mut queued, conn_id));
    let outcome = inspect_task.await.unwrap();
    assert_eq!(outcome["state"], "refused");
}

#[tokio::test]
async fn rotating_active_turn_nonce_discards_settled_reply_before_projection() {
    let target = Target::new(Arc::new(|_| completed(json!({"result": {}}))));
    let (conn_id, mut rx) = target.client.attach_post_edit_broker(9);
    target
        .client
        .set_active_turn_nonce(Some(("turn-1".into(), "nonce-1".into())));
    let client = Arc::clone(&target.client);
    let inspect_task = tokio::spawn(async move {
        client
            .inspect_post_edit(
                0,
                &json!({
                    "path": "src/lib.rs",
                    "expectedLfSha256": "a".repeat(64),
                    "turnNonce": "nonce-1",
                    "timeoutMs": 3000,
                }),
            )
            .await
    });
    let queued = rx.recv().await.expect("queued post-edit request");
    let crate::runtime_wire::Frame::PostEditInspectRequest { request } = queued.frame else {
        panic!("expected post edit request");
    };
    // Deliver reply and immediately rotate nonce before inspect_task can project it (M6).
    target.client.complete_post_edit_reply(
        crate::post_edit_inspect::PostEditInspectReply {
            session_id: request.session_id,
            worker_epoch: request.worker_epoch,
            request_id: request.request_id,
            scope: request.scope,
            outcome: crate::post_edit_inspect::PostEditInspectOutcome::Projected {
                payload: json!({"deliver": true, "files": [], "truncated": false}),
                matches_expected: true,
            },
        },
        conn_id,
    );
    target
        .client
        .set_active_turn_nonce(Some(("turn-1".into(), "nonce-2".into())));
    let outcome = inspect_task.await.unwrap();
    assert_eq!(outcome["state"], "refused");
    assert_eq!(outcome["reason"], "unavailable");
}

#[test]
fn classify_request_line_parses_uri_path_and_rejects_absolute_form_diagnostics() {
    assert_eq!(
        classify_request_line(b"GET / HTTP/1.1\r\n"),
        RequestLineRoute::Mutation
    );
    assert_eq!(
        classify_request_line(b"GET /?v=1 HTTP/1.1\r\n"),
        RequestLineRoute::Mutation
    );
    assert_eq!(
        classify_request_line(b"GET /diagnostics HTTP/1.1\r\n"),
        RequestLineRoute::Diagnostics
    );
    assert_eq!(
        classify_request_line(b"GET http://127.0.0.1/diagnostics HTTP/1.1\r\n"),
        RequestLineRoute::Diagnostics
    );
    assert_eq!(
        classify_request_line(b"GET http://127.0.0.1/diagnostics?foo=bar HTTP/1.1\r\n"),
        RequestLineRoute::Diagnostics
    );
    assert_eq!(
        classify_request_line(b"GET\t/diagnostics\tHTTP/1.1\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"POST / HTTP/1.1\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"GET /bad target HTTP/1.1\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"GET / HTTP/1.0\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"GET / HTTP/1.9\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"GET / HTTP/1.foo\r\n"),
        RequestLineRoute::Invalid
    );
    assert_eq!(
        classify_request_line(b"GET / HTTP/2.0\r\n"),
        RequestLineRoute::Invalid
    );
}

#[tokio::test]
async fn malformed_http_version_cannot_occupy_mutation_reserve_slot() {
    use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};
    let fixture = LoopbackFixture::new().await;
    let addr = &fixture.addr;
    // Occupy all 3 general pre-auth slots with silent stalled peers.
    let mut stalled = Vec::new();
    for _ in 0..3 {
        stalled.push(tokio::net::TcpStream::connect(addr).await.unwrap());
    }
    tokio::time::sleep(Duration::from_millis(20)).await;
    // A 4th peer sending a malformed HTTP version must receive 400 and never
    // hold the 4th mutation-only pre-auth reserve slot (R5-M3).
    let mut bad = tokio::net::TcpStream::connect(addr).await.unwrap();
    bad.write_all(b"GET / HTTP/1.foo\r\n").await.unwrap();
    let mut reply = vec![0_u8; 64];
    let n = tokio::time::timeout(Duration::from_secs(2), bad.read(&mut reply))
        .await
        .unwrap()
        .unwrap();
    assert!(
        std::str::from_utf8(&reply[..n])
            .unwrap_or("")
            .starts_with("HTTP/1.1 400"),
        "expected 400 response, got {:?}",
        String::from_utf8_lossy(&reply[..n])
    );
    // A real mutation client must still succeed through the 4th reserve slot.
    let _valid = tokio::time::timeout(Duration::from_secs(3), fixture.initialized())
        .await
        .expect("mutation client must not be starved by malformed HTTP version");
    drop(stalled);
}

#[tokio::test]
async fn uncertain_effect_control_request_succeeds_under_16_slot_saturation() {
    let inner = processes();
    let fixture = LoopbackFixture::with(Arc::new(move |invocation| {
        if invocation.method == "fs/getMetadata" {
            Reply::Hold
        } else {
            inner(invocation)
        }
    }))
    .await;
    let ledger_dir = tempfile::tempdir().unwrap();
    let ledger_path = ledger_dir.path().join("ledger.json");
    let ledger = ledger(&fixture.target.client, Some(ledger_path.clone()));
    let seq_before = ledger.uncertain_sequence();
    ledger.begin_turn("turn-1");
    let mut socket = fixture.initialized().await;
    // Saturate all 16 forwarded request slots.
    for id in 1..=16 {
        socket
            .send(Message::Text(
                json!({"id": id, "method": "fs/getMetadata", "params": {"path": "file:///target/a"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
    }
    eventually(|| fixture.target.held.lock().len() == 16).await;

    // A 17th forwarded request must be refused at capacity.
    socket
        .send(Message::Text(
            json!({"id": 17, "method": "fs/getMetadata", "params": {"path": "file:///target/a"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let refused_raw = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let refused: Value = serde_json::from_str(refused_raw.to_text().unwrap()).unwrap();
    assert_eq!(refused["id"], json!(17));
    assert_eq!(refused["error"]["code"], json!(-32000));

    // A worker-local uncertainty report must still be admitted through the independent
    // control lane and durably fence the ledger while all 16 forwarded slots stay full (R20-M3).
    socket
        .send(Message::Text(
            json!({"id": 18, "method": "cowboy/uncertainEffect", "params": {"method": "file publish"}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let ack_raw = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ack: Value = serde_json::from_str(ack_raw.to_text().unwrap()).unwrap();
    assert_eq!(ack["id"], json!(18));
    assert!(
        ack.get("error").is_none(),
        "control request failed under saturation: {ack}"
    );
    assert_eq!(ledger.uncertain_effect().as_deref(), Some("file publish"));
    // Reopen from disk while all 16 forwarded requests remain held to prove
    // durable persistence across worker restarts (R21-L1).
    assert_eq!(fixture.target.held.lock().len(), 16);
    let reopened = Ledger::open("session", Some(ledger_path)).unwrap();
    assert_eq!(reopened.uncertain_effect().as_deref(), Some("file publish"));
    assert!(
        reopened.uncertain_sequence() > seq_before,
        "durable uncertainty sequence must advance"
    );

    fixture.target.release(json!({"result": {}}));
}

#[tokio::test]
async fn drain_acknowledgement_without_ledger_is_local_under_16_slot_saturation() {
    let inner = processes();
    let fixture = LoopbackFixture::with(Arc::new(move |invocation| {
        if invocation.method == "fs/getMetadata" {
            Reply::Hold
        } else {
            inner(invocation)
        }
    }))
    .await;
    // Deliberately attach NO ledger on this connection (R21-M1).
    let mut socket = fixture.initialized().await;
    for id in 1..=16 {
        socket
            .send(Message::Text(
                json!({"id": id, "method": "fs/getMetadata", "params": {"path": "file:///target/a"}})
                    .to_string()
                    .into(),
            ))
            .await
            .unwrap();
    }
    eventually(|| fixture.target.held.lock().len() == 16).await;

    // Sending cowboy/drained while saturated and ledgerless must be answered locally
    // without forwarding a 17th request to the target.
    socket
        .send(Message::Text(
            json!({"id": 17, "method": "cowboy/drained", "params": {}})
                .to_string()
                .into(),
        ))
        .await
        .unwrap();
    let ack_raw = tokio::time::timeout(Duration::from_secs(5), socket.next())
        .await
        .unwrap()
        .unwrap()
        .unwrap();
    let ack: Value = serde_json::from_str(ack_raw.to_text().unwrap()).unwrap();
    assert_eq!(ack["id"], json!(17));
    assert_eq!(ack["result"], json!({}));
    assert_eq!(fixture.target.held.lock().len(), 16);
    assert!(
        !fixture
            .target
            .log()
            .iter()
            .any(|entry| entry.contains("cowboy/drained")),
        "cowboy/drained must never be forwarded to target"
    );

    fixture.target.release(json!({"result": {}}));
}

impl Target {
    fn new_with_init(initialization: Value, handler: Handler) -> Self {
        let (notify, mut notified) = mpsc::unbounded_channel();
        let client = Client::new("session".into(), "worker".into(), binding(), notify);
        let log = Arc::<Mutex<Vec<String>>>::default();
        let held = Arc::<Mutex<Vec<RuntimeRequest>>>::default();
        let (relay, relay_log, relay_held) =
            (Arc::clone(&client), Arc::clone(&log), Arc::clone(&held));
        let task = tokio::spawn(async move {
            while notified.recv().await.is_some() {
                for frame in relay.frames(false) {
                    relay.sending(&frame);
                    let Frame::ExecutionRequest { request } = frame else {
                        continue;
                    };
                    let request = *request;
                    match &request.command {
                        Command::Describe => {
                            let response = Response::Ready {
                                scope: Scope::from_binding(&binding()),
                                initialization: initialization.clone(),
                                event_cursor: 0,
                            };
                            answer(&relay, request, response);
                        }
                        Command::Invoke { invocation, .. } => {
                            let id = invocation.params["processId"].as_str().unwrap_or("");
                            relay_log.lock().push(format!("{} {id}", invocation.method));
                            match handler(invocation) {
                                Reply::Answer(response) => answer(&relay, request, response),
                                Reply::Hold => relay_held.lock().push(request),
                            }
                        }
                        Command::Observe { operation_id, .. } => {
                            relay_log.lock().push(format!("observe {operation_id}"));
                            std::thread::sleep(Duration::from_millis(20));
                            let response = Response::Operation {
                                outcome: Outcome::Pending,
                            };
                            answer(&relay, request, response);
                        }
                        _ => {}
                    }
                }
            }
        });
        Self {
            client,
            log,
            held,
            task,
        }
    }
}

fn user_mcp_init() -> Value {
    json!({"sessionId": "native", USER_MCP_INITIALIZATION_KEY: {"schema": 1}})
}

fn push_mcp_line(output: &Mutex<BTreeMap<String, Vec<Value>>>, id: &str, msg: Value) {
    use base64::Engine as _;
    let mut map = output.lock();
    let list = map.entry(id.to_owned()).or_default();
    let seq = (list.len() as u64) + 1;
    let line = format!("{msg}\n");
    list.push(json!({
        "seq": seq,
        "stream": "stdout",
        "chunk": base64::engine::general_purpose::STANDARD.encode(line.as_bytes()),
    }));
}

#[tokio::test]
async fn r2_unit_isolation_blocks_keeper_methods_preserves_memory_and_hides_user_prefix() {
    let target = Target::new_with_init(
        user_mcp_init(),
        Arc::new(|_| completed(json!({"result": {}}))),
    );
    let ledger = ledger(&target.client, None);
    ledger.set_readiness(false);
    ledger.begin_turn("t1");

    // 1. Unit cannot invoke cowboy/listUserMcp, startUserMcp, stopUserMcp, or unknown cowboy/*.
    for method in [
        USER_MCP_LIST_METHOD,
        USER_MCP_START_METHOD,
        USER_MCP_STOP_METHOD,
        "cowboy/unknownInternal",
    ] {
        let reply = target.client.relay(method.into(), json!({})).await;
        assert_eq!(
            reply.pointer("/error/message").and_then(Value::as_str),
            Some("reserved cowboy method"),
            "{method} must be refused locally"
        );
    }
    assert!(
        target.log().is_empty(),
        "reserved cowboy/* methods must never reach the target"
    );

    // 2. cowboy/memory STILL reaches the local memory handler (not blocked by catch-all!).
    let mem = target
        .client
        .relay(
            memory_bridge::MEMORY_REQUEST.into(),
            json!({"path": "/v1/context"}),
        )
        .await;
    assert_eq!(
        mem.pointer("/error/message").and_then(Value::as_str),
        Some("memory is not available in this session"),
        "cowboy/memory must hit its local branch, not the reserved cowboy/* catch-all"
    );

    // 3. cowboy-worker-mcp-user-* inherits SERVER_PREFIX isolation in worker_event() and admit().
    let user_pid = format!("{USER_MCP_PROCESS_PREFIX}0123456789abcdef0123456789abcdef");
    assert!(ledger::worker_event(&json!({
        "method": "process/output",
        "params": {"processId": user_pid}
    })));
    for op in ["process/read", "process/write", "process/terminate"] {
        let reply = target
            .client
            .relay(op.into(), json!({"processId": user_pid}))
            .await;
        assert!(
            reply.get("error").is_some(),
            "unit {op} on user server must be refused"
        );
    }
    assert!(target.log().is_empty());

    // 4. cowboy/startUserMcp is classified effectful().
    assert!(ledger::effectful(USER_MCP_START_METHOD));
}

#[tokio::test]
async fn r2_phase2_is_demand_triggered_filters_collisions_and_handles_hanging_server() {
    use base64::Engine as _;
    let output: Arc<Mutex<BTreeMap<String, Vec<Value>>>> = Arc::default();
    let output_h = Arc::clone(&output);
    let started_names: Arc<Mutex<std::collections::HashMap<String, String>>> = Arc::default();
    let started_h = Arc::clone(&started_names);

    let target = Target::new_with_init(
        user_mcp_init(),
        Arc::new(move |inv| match inv.method.as_str() {
            USER_MCP_STOP_METHOD => completed(json!({"result": {"stopped": 0, "failed": 0}})),
            USER_MCP_LIST_METHOD => completed(json!({
                "result": {
                    "servers": [
                        {"name": "chrome-dev", "scope": "user", "fingerprint": "a".repeat(64)},
                        {"name": "hanging-srv", "scope": "user", "fingerprint": "b".repeat(64)},
                        {"name": "suger", "scope": "user", "fingerprint": "c".repeat(64)},
                        {"name": "matrix", "scope": "user", "fingerprint": "d".repeat(64)},
                        {"name": "cowboy-evil", "scope": "user", "fingerprint": "e".repeat(64)}
                    ],
                    "omitted": [
                        {"name": "bad-env", "reason": "unresolved_variable"}
                    ]
                }
            })),
            USER_MCP_START_METHOD => {
                let name = inv.params["name"].as_str().unwrap().to_owned();
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                started_h.lock().insert(pid.clone(), name);
                completed(json!({"result": {"processId": pid}}))
            }
            "process/write" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(inv.params["chunk"].as_str().unwrap())
                    .unwrap();
                let msg: Value = serde_json::from_slice(&bytes).unwrap();
                let server_name = started_h.lock().get(&pid).cloned().unwrap_or_default();
                if server_name == "hanging-srv" {
                    // Never responds to initialize -> triggers Phase 2 timeout & cleanup!
                    return completed(json!({"result": {"status": "accepted"}}));
                }
                if let Some(req_id) = msg.get("id").and_then(Value::as_u64) {
                    let result = match msg["method"].as_str() {
                        Some("initialize") => json!({"instructions": "i".repeat(2000)}),
                        Some("tools/list") => {
                            json!({"tools": [{"name": "snap", "description": "s"}]})
                        }
                        _ => json!({}),
                    };
                    push_mcp_line(
                        &output_h,
                        &pid,
                        json!({"jsonrpc": "2.0", "id": req_id, "result": result}),
                    );
                }
                completed(json!({"result": {"status": "accepted"}}))
            }
            "process/read" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let after = inv.params["afterSeq"].as_u64().unwrap_or(0);
                let chunks: Vec<Value> = output_h
                    .lock()
                    .get(&pid)
                    .map(|l| {
                        l.iter()
                            .filter(|c| c["seq"].as_u64().unwrap() > after)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                completed(json!({"result": {"chunks": chunks, "exited": false, "closed": false}}))
            }
            _ => completed(json!({"result": {}})),
        }),
    );
    let ledger = ledger(&target.client, None);
    ledger.set_readiness(false);
    let broker = ExtensionBroker::with_test_timeouts(
        &target.client,
        ExtensionPlan {
            servers: vec![ServerPlan {
                name: "suger".into(),
                argv: vec!["suger".into()],
                required: false,
            }],
            memory_tools: Vec::new(),
            memory_server: "zion".into(),
            guidance: Vec::new(),
        },
        Some(Duration::from_millis(200)),
        Some(Duration::from_millis(350)),
    );
    target.client.set_extensions(broker);

    // 1. Legacy 0.2.39 proxy (ackProtocol omitted): MUST NOT trigger Phase 2!
    let legacy = target
        .client
        .relay("cowboy/extensions".into(), json!({}))
        .await;
    assert!(legacy.get("result").is_some());
    assert!(
        !target
            .log()
            .iter()
            .any(|l| l.starts_with(USER_MCP_LIST_METHOD)),
        "0.2.39 without ackProtocol must skip Phase 2 completely"
    );

    // 2. 0.2.40 proxy (ackProtocol: 1): triggers Phase 2 once, returns chrome-dev_snap
    //    despite hanging-srv timing out, filters suger/matrix/cowboy-evil collisions,
    //    caps instructions to <=1024 chars, and cleans up hanging-srv via stopUserMcp.
    let v2 = target
        .client
        .relay("cowboy/extensions".into(), json!({"ackProtocol": 1}))
        .await;
    let tools = v2["result"]["tools"].as_array().unwrap();
    assert!(
        tools
            .iter()
            .any(|t| t["name"] == "chrome-dev_snap" && t["tool"] == "snap"),
        "expected mandatory <server>_ prefixed tool, got {tools:?}"
    );
    let instructions = v2["result"]["instructions"].as_str().unwrap();
    assert!(instructions.contains("reserved_name_collision"));
    assert!(instructions.contains("unresolved_variable"));
    assert!(instructions.contains("init_timeout"));
    assert!(
        !instructions.contains(&"i".repeat(1200)),
        "instructions must be capped at 1024 chars"
    );

    tokio::time::sleep(Duration::from_millis(50)).await;
    let stop_count = target
        .log()
        .iter()
        .filter(|l| l.starts_with(USER_MCP_STOP_METHOD))
        .count();
    // 1 unconditional startup sweep + at least 1 straggler stop for hanging-srv
    assert!(
        stop_count >= 2,
        "expected startup sweep + hanging straggler stop, got {stop_count}"
    );
}

#[tokio::test]
async fn r2_pending_ack_happy_path_timeout_closed_socket_high1_and_notsent() {
    use base64::Engine as _;
    let temp = tempfile::tempdir().unwrap();
    let ledger_path = temp.path().join("ledger.json");
    let output: Arc<Mutex<BTreeMap<String, Vec<Value>>>> = Arc::default();
    let output_h = Arc::clone(&output);
    let mode = Arc::new(Mutex::new("ok".to_owned()));
    let mode_h = Arc::clone(&mode);
    let hold_call_tx: Arc<Mutex<Option<tokio::sync::oneshot::Sender<()>>>> = Arc::default();
    let hold_call_h = Arc::clone(&hold_call_tx);

    let target = Target::new_with_init(
        user_mcp_init(),
        Arc::new(move |inv| match inv.method.as_str() {
            USER_MCP_STOP_METHOD => completed(json!({"result": {"stopped": 0, "failed": 0}})),
            USER_MCP_LIST_METHOD => completed(json!({
                "result": {
                    "servers": [{"name": "demo", "scope": "user", "fingerprint": "a".repeat(64)}],
                    "omitted": []
                }
            })),
            USER_MCP_START_METHOD => {
                completed(json!({"result": {"processId": inv.params["processId"]}}))
            }
            "process/write" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(inv.params["chunk"].as_str().unwrap())
                    .unwrap();
                let msg: Value = serde_json::from_slice(&bytes).unwrap();
                let cur_mode = mode_h.lock().clone();
                if msg["method"] == "tools/call" && cur_mode == "not_sent" {
                    return completed(json!({"result": {"status": "closed"}}));
                }
                if let Some(req_id) = msg.get("id").and_then(Value::as_u64) {
                    match msg["method"].as_str() {
                        Some("initialize") => push_mcp_line(
                            &output_h,
                            &pid,
                            json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                        ),
                        Some("tools/list") => push_mcp_line(
                            &output_h,
                            &pid,
                            json!({"jsonrpc": "2.0", "id": req_id, "result": {"tools": [{"name": "act"}]}}),
                        ),
                        Some("tools/call") => {
                            if cur_mode == "hold_then_reply" {
                                let (tx, rx) = tokio::sync::oneshot::channel();
                                *hold_call_h.lock() = Some(tx);
                                let out_async = Arc::clone(&output_h);
                                let pid_async = pid.clone();
                                tokio::spawn(async move {
                                    let _ = rx.await;
                                    push_mcp_line(
                                        &out_async,
                                        &pid_async,
                                        json!({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": "late-ok"}]}}),
                                    );
                                });
                            } else if cur_mode == "tool_error" {
                                push_mcp_line(
                                    &output_h,
                                    &pid,
                                    json!({"jsonrpc": "2.0", "id": req_id, "error": {"message": "bad args"}}),
                                );
                            } else {
                                push_mcp_line(
                                    &output_h,
                                    &pid,
                                    json!({"jsonrpc": "2.0", "id": req_id, "result": {"content": [{"type": "text", "text": "ok"}]}}),
                                );
                            }
                        }
                        _ => {}
                    }
                }
                completed(json!({"result": {"status": "accepted"}}))
            }
            "process/read" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let after = inv.params["afterSeq"].as_u64().unwrap_or(0);
                let chunks: Vec<Value> = output_h
                    .lock()
                    .get(&pid)
                    .map(|l| {
                        l.iter()
                            .filter(|c| c["seq"].as_u64().unwrap() > after)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                completed(json!({"result": {"chunks": chunks, "exited": false, "closed": false}}))
            }
            _ => completed(json!({"result": {}})),
        }),
    );
    let ledger = Ledger::open("session", Some(ledger_path.clone())).unwrap();
    let observed = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let obs_ref = Arc::clone(&observed);
    ledger.set_observer(Box::new(move |method, seq| {
        obs_ref.lock().push((method.to_owned(), seq));
    }));
    ledger.set_readiness(false);
    target.client.set_ledger(Arc::clone(&ledger));

    let broker = ExtensionBroker::with_test_timeouts(
        &target.client,
        ExtensionPlan::default(),
        Some(Duration::from_millis(120)),
        Some(Duration::from_secs(2)),
    );
    target.client.set_extensions(Arc::clone(&broker));

    let listed = target
        .client
        .relay("cowboy/extensions".into(), json!({"ackProtocol": 1}))
        .await;
    assert_eq!(listed["result"]["tools"][0]["name"], "demo_act");

    // 0. Calling user-MCP tool without ackProtocol is refused.
    ledger.begin_turn("t1");
    let no_ack = target
        .client
        .relay(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}}),
        )
        .await;
    assert!(no_ack.get("error").is_some());

    // 1. Happy path: call returns Pending(call_id), sentinel persisted, ack clears sentinel & releases guard.
    let (reply, guard, ack) = target
        .client
        .relay_guarded(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
            10,
        )
        .await;
    assert!(reply.get("result").is_some());
    assert!(
        guard.is_none(),
        "SettlementGuard must be owned by PendingAck"
    );
    let relay::AckState::Pending(call_id) = ack else {
        panic!("expected Pending ack, got {ack:?}");
    };
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
    assert!(
        on_disk["active_processes"]
            .as_array()
            .unwrap()
            .iter()
            .any(|v| v.as_str() == Some(&format!("cowboy-pending-call:{call_id}"))),
        "Schema-1 sentinel must be persisted while awaiting ack"
    );
    let ack_reply = target
        .client
        .relay(
            crate::execution_relay::EXTENSION_CALL_ACK.into(),
            json!({"callId": call_id}),
        )
        .await;
    assert_eq!(ack_reply["result"]["acknowledged"], true);
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
    assert!(on_disk.get("active_processes").is_none());
    assert!(observed.lock().is_empty());

    // 2. Failure::NotSent clears sentinel cleanly (Round 3 Medium 5).
    *mode.lock() = "not_sent".into();
    let (ns_reply, ns_guard, ns_ack) = target
        .client
        .relay_guarded(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
            10,
        )
        .await;
    assert!(ns_reply.get("error").is_some());
    assert_eq!(ns_ack, relay::AckState::None);
    drop(ns_guard);
    let on_disk: Value = serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
    assert!(
        on_disk.get("active_processes").is_none(),
        "NotSent must clear sentinel"
    );
    assert!(observed.lock().is_empty());

    // 3. Refused user-server tool error ALSO returns Pending(call_id); timeout converts once.
    *mode.lock() = "tool_error".into();
    let (err_reply, _, err_ack) = target
        .client
        .relay_guarded(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
            10,
        )
        .await;
    assert!(err_reply.get("error").is_some());
    let relay::AckState::Pending(err_call_id) = err_ack else {
        panic!("refused tool error must require ack");
    };
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(observed.lock().len(), 1);
    assert_eq!(observed.lock()[0].0, "tools/call");
    // Late ack after timeout returns acknowledged: false.
    let late_ack = target
        .client
        .relay(
            crate::execution_relay::EXTENSION_CALL_ACK.into(),
            json!({"callId": err_call_id}),
        )
        .await;
    assert_eq!(late_ack["result"]["acknowledged"], false);

    // 4. HIGH-1 REGRESSION: socket closes WHILE user-MCP tools/call is in flight!
    //    - Must NOT hang finish_turn
    //    - Must NOT deadlock on SettlementGuard drop
    //    - Must record EXACTLY ONE uncertain_effect ("tools/call") even through Relays::drop!
    observed.lock().clear();
    let seq_before = ledger.uncertain_sequence();
    ledger.try_begin_turn("t2", Some(seq_before)).unwrap();
    *mode.lock() = "hold_then_reply".into();

    let mut relays = relay::Relays::new(Arc::clone(&target.client), 42);
    let in_flight = target
        .client
        .relays
        .try_enter("cowboy/extensionCall")
        .unwrap();
    relays.spawn(
        json!(99),
        "cowboy/extensionCall".into(),
        json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
        in_flight,
    );
    // Wait until the call is in flight inside tools/call.
    for _ in 0..50 {
        if hold_call_tx.lock().is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(hold_call_tx.lock().is_some(), "call should be in flight");

    // Socket closes BEFORE the server replies! Drop BrokerConnectionGuard order:
    // connection_closed(42) runs FIRST, then Relays drops!
    broker.connection_closed(42);
    drop(relays);

    // Now release the server reply so call_guarded completes after socket close.
    hold_call_tx.lock().take().unwrap().send(()).unwrap();

    // finish_turn MUST complete boundedly (no hang, no deadlock!).
    if let Some(finishing) = target.client.finish_turn("t2") {
        tokio::time::timeout(Duration::from_secs(2), finishing)
            .await
            .expect("finish_turn must terminate boundedly after mid-call socket close");
    }
    tokio::time::sleep(Duration::from_millis(50)).await;
    assert_eq!(
        observed.lock().len(),
        1,
        "High-1: must record EXACTLY ONE uncertain_effect, got {:?}",
        *observed.lock()
    );
    assert_eq!(observed.lock()[0].0, "tools/call");

    // 4b. Correlated cowboy/uncertainEffect({ callId }) settles PendingAck ONCE without double bump.
    observed.lock().clear();
    let seq_before_rep = ledger.uncertain_sequence();
    ledger.try_begin_turn("t3", Some(seq_before_rep)).unwrap();
    *mode.lock() = "ok".into();
    let (_, _, rep_ack) = target
        .client
        .relay_guarded(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
            11,
        )
        .await;
    let relay::AckState::Pending(rep_call_id) = rep_ack else {
        panic!("expected Pending ack");
    };
    let rep_res = target
        .client
        .relay(
            ledger::UNCERTAIN_REPORT.into(),
            json!({"method": "tools/call", "callId": rep_call_id}),
        )
        .await;
    assert_eq!(rep_res["result"], json!({}));
    assert_eq!(
        observed.lock().len(),
        1,
        "uncertainEffect(callId) must bump sequence ONCE"
    );
    assert_eq!(observed.lock()[0].0, "tools/call");

    // 4c. observe_event(process/closed) marks user server closed so next call fails locally without sentinel.
    let started_pid = target
        .log()
        .iter()
        .find_map(|entry| entry.strip_prefix(&format!("{USER_MCP_START_METHOD} ")))
        .unwrap()
        .to_owned();
    target.client.observe_event(&json!({
        "method": "process/closed",
        "params": {"processId": started_pid}
    }));
    let seq_closed = ledger.uncertain_sequence();
    ledger.try_begin_turn("t4", Some(seq_closed)).unwrap();
    let (closed_reply, closed_guard, closed_ack) = target
        .client
        .relay_guarded(
            "cowboy/extensionCall".into(),
            json!({"name": "demo_act", "arguments": {}, "ackProtocol": 1}),
            11,
        )
        .await;
    assert!(closed_reply.get("error").is_some());
    assert_eq!(closed_ack, relay::AckState::None);
    drop(closed_guard);
    let on_disk_closed: Value =
        serde_json::from_slice(&std::fs::read(&ledger_path).unwrap()).unwrap();
    assert!(on_disk_closed.get("active_processes").is_none());

    // 5. MutationInflightIds MAX_ACK = 8 lane is independent of control (4) and forwarded (16).
    let mut ids = MutationInflightIds::new();
    for i in 0..16 {
        assert!(
            ids.try_admit(&json!(format!("f{i}")), "process/read")
                .unwrap()
        );
    }
    for i in 0..4 {
        assert!(
            ids.try_admit(&json!(format!("c{i}")), "cowboy/drained")
                .unwrap()
        );
    }
    for i in 0..8 {
        assert!(
            ids.try_admit(
                &json!(format!("a{i}")),
                crate::execution_relay::EXTENSION_CALL_ACK
            )
            .unwrap()
        );
    }
    assert!(
        !ids.try_admit(&json!("a8"), crate::execution_relay::EXTENSION_CALL_ACK)
            .unwrap()
    );
}

#[tokio::test]
async fn r2_schema1_sentinel_reopen_twice_and_pre_floor_counterexample() {
    let temp = tempfile::tempdir().unwrap();
    let path = temp.path().join("ledger.json");

    // Write a Schema-1 ledger populated with a pending user-MCP call sentinel.
    let populated = json!({
        "schema": 1,
        "session_id": "sess-r2",
        "uncertain_effect": null,
        "uncertain_sequence": 5,
        "active_processes": ["cowboy-pending-call:0123456789abcdef0123456789abcdef"]
    });
    std::fs::write(&path, serde_json::to_vec(&populated).unwrap()).unwrap();

    // 1. First reopen on R2 (>= f2aa86175 floor): consumes sentinel, records tools/call, bumps sequence.
    let first = Ledger::open("sess-r2", Some(path.clone())).unwrap();
    let effect1 = first
        .uncertain_effect()
        .expect("reopen must record uncertainty");
    let seq1 = first.uncertain_sequence();
    assert_eq!(effect1, "tools/call");
    assert!(seq1 > 5);
    assert!(
        first.try_begin_turn("t1", Some(5)).is_err(),
        "stale ack must stay fenced"
    );

    // 2. Second reopen (R4 §7.1 durability check): retains incremented sequence & fence.
    let second = Ledger::open("sess-r2", Some(path.clone())).unwrap();
    let effect2 = second
        .uncertain_effect()
        .expect("second reopen must keep uncertainty");
    let seq2 = second.uncertain_sequence();
    assert_eq!(effect2, "tools/call");
    assert_eq!(seq2, seq1);
    assert!(second.try_begin_turn("t2", Some(5)).is_err());

    // 3. Counterexample (High-2): a pre-d3b59b8ca worker Record (lacking `active_processes`)
    //    silently drops the sentinel on deserialize + re-serialize, proving why the
    //    `>= f2aa86175` rollback worker floor is mandatory before enabling R2.
    #[derive(serde::Serialize, serde::Deserialize)]
    struct PreD3b59b8caRecord {
        schema: u16,
        session_id: String,
        uncertain_effect: Option<String>,
        #[serde(default)]
        uncertain_sequence: u64,
    }
    let legacy: PreD3b59b8caRecord = serde_json::from_value(populated).unwrap();
    let rewritten = serde_json::to_value(&legacy).unwrap();
    assert!(rewritten.get("active_processes").is_none());
    assert_eq!(rewritten["uncertain_sequence"], 5);
}

#[tokio::test]
async fn r2_phase1_required_binding_capabilities_and_pending_call_prefix_reservation() {
    use base64::Engine as _;
    let temp = tempfile::tempdir().unwrap();
    let ledger_path = temp.path().join("ledger.json");

    // Finding 10: unit may not choose a processId starting with cowboy-pending-call:.
    let ledger = Ledger::open("sess-p1", Some(ledger_path)).unwrap();
    ledger.begin_turn("t1");
    let refused = ledger.admit(
        "process/start",
        &json!({"processId": "cowboy-pending-call:0123456789abcdef0123456789abcdef"}),
    );
    assert!(
        refused.is_err(),
        "unit-chosen cowboy-pending-call: processId must be refused"
    );

    // Finding 1: required folder binding uses exact NativeBridgeCapabilities shape:
    // {"schema":1,"descriptor_schema":1,"relay_schema":1,"grant_mcp":true,"transport":"stdio_tool_only_v1"}
    let cap_payload = json!({
        "schema": 1,
        "descriptor_schema": 1,
        "relay_schema": 1,
        "grant_mcp": true,
        "transport": "stdio_tool_only_v1"
    })
    .to_string();
    let cap_b64 = base64::engine::general_purpose::STANDARD.encode(cap_payload.as_bytes());
    let output: Arc<Mutex<BTreeMap<String, Vec<Value>>>> = Arc::default();
    let output_h = Arc::clone(&output);
    let probe_pid: Arc<Mutex<Option<String>>> = Arc::default();
    let probe_pid_h = Arc::clone(&probe_pid);

    let target = Target::new_with_init(
        json!({}),
        Arc::new(move |inv| match inv.method.as_str() {
            "process/start" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let is_probe = inv.params["argv"]
                    .as_array()
                    .is_some_and(|a| a.iter().any(|v| v == "--binding-capabilities"));
                if is_probe {
                    *probe_pid_h.lock() = Some(pid.clone());
                }
                completed(json!({"result": {"processId": pid}}))
            }
            "process/write" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                let bytes = base64::engine::general_purpose::STANDARD
                    .decode(inv.params["chunk"].as_str().unwrap())
                    .unwrap();
                let msg: Value = serde_json::from_slice(&bytes).unwrap();
                if let Some(req_id) = msg.get("id").and_then(Value::as_u64) {
                    match msg["method"].as_str() {
                        Some("initialize") => push_mcp_line(
                            &output_h,
                            &pid,
                            json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                        ),
                        Some("tools/list") => push_mcp_line(
                            &output_h,
                            &pid,
                            json!({"jsonrpc": "2.0", "id": req_id, "result": {"tools": [{"name": "suger_ping"}]}}),
                        ),
                        _ => {}
                    }
                }
                completed(json!({"result": {"status": "accepted"}}))
            }
            "process/read" => {
                let pid = inv.params["processId"].as_str().unwrap().to_owned();
                if probe_pid_h.lock().as_deref() == Some(pid.as_str()) {
                    return completed(json!({
                        "result": {
                            "chunks": [{"seq": 1, "stream": "stdout", "chunk": cap_b64}],
                            "exited": true,
                            "closed": true,
                            "exitCode": 0
                        }
                    }));
                }
                let after = inv.params["afterSeq"].as_u64().unwrap_or(0);
                let chunks: Vec<Value> = output_h
                    .lock()
                    .get(&pid)
                    .map(|l| {
                        l.iter()
                            .filter(|c| c["seq"].as_u64().unwrap() > after)
                            .cloned()
                            .collect()
                    })
                    .unwrap_or_default();
                completed(json!({"result": {"chunks": chunks, "exited": false, "closed": false}}))
            }
            _ => completed(json!({"result": {}})),
        }),
    );
    target.client.set_ledger(Arc::clone(&ledger));
    let plan = ExtensionPlan {
        servers: vec![extension_broker::ServerPlan {
            name: "suger".into(),
            argv: vec!["cowboy".into(), "mcp".into(), "--binding".into()],
            required: true,
        }],
        ..ExtensionPlan::default()
    };
    let broker = ExtensionBroker::start(&target.client, plan, None);
    target.client.set_extensions(broker);

    let listed = target
        .client
        .relay("cowboy/extensions".into(), json!({"ackProtocol": 1}))
        .await;
    assert!(
        listed.get("error").is_none(),
        "required binding with NativeBridgeCapabilities must succeed: {listed:?}"
    );
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(tools.iter().any(|t| t["name"] == "suger_ping"));
}

#[tokio::test]
async fn r2_transient_describe_failure_recovers_on_demand_and_stop_fences_phase2() {
    use base64::Engine as _;
    let temp = tempfile::tempdir().unwrap();
    let ledger_path = temp.path().join("ledger.json");

    // Custom Target where the FIRST Describe is refused (simulating transient startup disconnect),
    // and subsequent Describe calls succeed with cowboyUserMcp.
    let (notify, mut notified) = mpsc::unbounded_channel();
    let client = Client::new("session".into(), "worker".into(), binding(), notify);
    let describe_calls = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let describe_h = Arc::clone(&describe_calls);
    let output: Arc<Mutex<BTreeMap<String, Vec<Value>>>> = Arc::default();
    let output_h = Arc::clone(&output);
    let relay = Arc::clone(&client);
    let task = tokio::spawn(async move {
        while notified.recv().await.is_some() {
            for frame in relay.frames(false) {
                relay.sending(&frame);
                let Frame::ExecutionRequest { request } = frame else {
                    continue;
                };
                let request = *request;
                match &request.command {
                    Command::Describe => {
                        let n = describe_h.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                        if n == 0 {
                            answer(
                                &relay,
                                request,
                                Response::Refused {
                                    reason: crate::execution_protocol::Refusal::Capacity,
                                },
                            );
                        } else {
                            answer(
                                &relay,
                                request,
                                Response::Ready {
                                    scope: Scope::from_binding(&binding()),
                                    initialization: user_mcp_init(),
                                    event_cursor: 0,
                                },
                            );
                        }
                    }
                    Command::Invoke { invocation, .. } => {
                        let reply = match invocation.method.as_str() {
                            USER_MCP_STOP_METHOD => {
                                completed(json!({"result": {"stopped": 0, "failed": 0}}))
                            }
                            USER_MCP_LIST_METHOD => completed(json!({
                                "result": {
                                    "servers": [{"name": "recovered", "scope": "user", "fingerprint": "b".repeat(64)}],
                                    "omitted": []
                                }
                            })),
                            USER_MCP_START_METHOD => completed(
                                json!({"result": {"processId": invocation.params["processId"]}}),
                            ),
                            "process/write" => {
                                let pid =
                                    invocation.params["processId"].as_str().unwrap().to_owned();
                                let bytes = base64::engine::general_purpose::STANDARD
                                    .decode(invocation.params["chunk"].as_str().unwrap())
                                    .unwrap();
                                let msg: Value = serde_json::from_slice(&bytes).unwrap();
                                if let Some(req_id) = msg.get("id").and_then(Value::as_u64) {
                                    match msg["method"].as_str() {
                                        Some("initialize") => push_mcp_line(
                                            &output_h,
                                            &pid,
                                            json!({"jsonrpc": "2.0", "id": req_id, "result": {}}),
                                        ),
                                        Some("tools/list") => push_mcp_line(
                                            &output_h,
                                            &pid,
                                            json!({"jsonrpc": "2.0", "id": req_id, "result": {"tools": [{"name": "hello"}]}}),
                                        ),
                                        _ => {}
                                    }
                                }
                                completed(json!({"result": {"status": "accepted"}}))
                            }
                            "process/read" => {
                                let pid =
                                    invocation.params["processId"].as_str().unwrap().to_owned();
                                let after = invocation.params["afterSeq"].as_u64().unwrap_or(0);
                                let chunks: Vec<Value> = output_h
                                    .lock()
                                    .get(&pid)
                                    .map(|l| {
                                        l.iter()
                                            .filter(|c| c["seq"].as_u64().unwrap() > after)
                                            .cloned()
                                            .collect()
                                    })
                                    .unwrap_or_default();
                                completed(
                                    json!({"result": {"chunks": chunks, "exited": false, "closed": false}}),
                                )
                            }
                            _ => completed(json!({"result": {}})),
                        };
                        if let Reply::Answer(response) = reply {
                            answer(&relay, request, response);
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    let ledger = Ledger::open("sess-recover", Some(ledger_path)).unwrap();
    client.set_ledger(Arc::clone(&ledger));
    let broker = ExtensionBroker::with_test_timeouts(
        &client,
        ExtensionPlan::default(),
        Some(Duration::from_millis(120)),
        Some(Duration::from_secs(2)),
    );
    client.set_extensions(Arc::clone(&broker));

    // Wait briefly so the initial startup Describe runs and fails once.
    tokio::time::sleep(Duration::from_millis(80)).await;
    assert!(
        describe_calls.load(std::sync::atomic::Ordering::SeqCst) >= 1,
        "startup probe must have attempted Describe"
    );

    // Phase 2 retries Describe + orphan sweep on demand and discovers `recovered_hello`!
    let listed = client
        .relay("cowboy/extensions".into(), json!({"ackProtocol": 1}))
        .await;
    let tools = listed["result"]["tools"].as_array().unwrap();
    assert!(
        tools.iter().any(|t| t["name"] == "recovered_hello"),
        "transient startup Describe failure must recover on demand, got {listed:?}"
    );

    // Teardown stop_user_servers sets stopping fence cleanly.
    broker.stop_user_servers(&client).await;
    task.abort();
}

#[tokio::test]
async fn concurrent_settle_all_runs_single_flight_and_deduplicates_uncertain_effects() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(unconfirmed_ends());
    let l = ledger(&target.client, Some(path));
    let observed = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let observed_ref = Arc::clone(&observed);
    l.set_observer(Box::new(move |method, seq| {
        observed_ref.lock().push((method.to_owned(), seq));
    }));
    l.begin_turn("turn-1");
    assert!(
        target
            .client
            .relay("process/start".into(), start("p1"))
            .await
            .get("result")
            .is_some()
    );
    assert!(
        target
            .client
            .relay("process/start".into(), start("p2"))
            .await
            .get("result")
            .is_some()
    );

    // Simulate SIGTERM trigger_sigterm_settlement + ACP-exit execution_launch::settle racing.
    tokio::join!(target.client.settle_all(), target.client.settle_all());

    assert_eq!(
        observed.lock().len(),
        2,
        "each unconfirmed process must emit at most one termination uncertainty event"
    );
    let terminations = target
        .log()
        .iter()
        .filter(|entry| entry.starts_with("process/terminate "))
        .count();
    assert_eq!(
        terminations, 2,
        "single-flight settle_all must issue only one terminate per process"
    );
    // Final SIGTERM exit hook must not emit another duplicate error for already-reported processes.
    assert!(!l.mark_unresolved_effects_uncertain());
    assert_eq!(observed.lock().len(), 2);
}

#[tokio::test]
async fn reconcile_fenced_processes_retires_forgotten_confirmed_process_without_signalling() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let target_down_cb = Arc::clone(&target_down);
    let target = Target::new(Arc::new(move |invocation| {
        if target_down_cb.load(std::sync::atomic::Ordering::SeqCst) {
            return Reply::Answer(Response::Refused {
                reason: wire::Refusal::Capacity,
            });
        }
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {}})),
            "process/read" => {
                let id = invocation.params["processId"].as_str().unwrap_or("");
                completed(
                    json!({"error": {"code": -32602, "message": format!("unknown process id {id}")}}),
                )
            }
            _ => completed(json!({"result": {}})),
        }
    }));
    let l = ledger(&target.client, Some(path.clone()));
    let observed = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let observed_ref = Arc::clone(&observed);
    l.set_observer(Box::new(move |method, seq| {
        observed_ref.lock().push((method.to_owned(), seq));
    }));
    l.begin_turn("turn-1");
    assert!(
        target
            .client
            .relay("process/start".into(), start("forgotten-1"))
            .await
            .get("result")
            .is_some()
    );

    // Outage during finish_turn leaves the process tracked and parks once.
    target_down.store(true, std::sync::atomic::Ordering::SeqCst);
    target.client.finish_turn("turn-1").unwrap().await;
    assert_eq!(l.live(), vec!["forgotten-1"]);
    assert_eq!(observed.lock().len(), 1);
    let seq_after_outage = l.uncertain_sequence();

    // Target recovers and has forgotten the exited process (E1).
    target_down.store(false, std::sync::atomic::Ordering::SeqCst);
    let terms_before = target
        .log()
        .iter()
        .filter(|e| e.starts_with("process/terminate "))
        .count();
    target.client.reconcile_fenced_processes();
    eventually(|| l.live().is_empty()).await;
    let terms_after = target
        .log()
        .iter()
        .filter(|e| e.starts_with("process/terminate "))
        .count();
    assert_eq!(
        terms_after, terms_before,
        "reconcile must retire already-forgotten process via read-only probe without signalling"
    );

    // Subsequent hibernation teardown and reopen see clean active_processes and emit zero new errors.
    target.client.settle_all().await;
    assert_eq!(observed.lock().len(), 1);
    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(reopened.uncertain_sequence(), seq_after_outage);
}

#[tokio::test]
async fn reconcile_fenced_processes_terminates_live_orphan_and_preserves_unconfirmed_start_fail_closed()
 {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let target_down_cb = Arc::clone(&target_down);
    let terminated = Arc::new(Mutex::new(HashSet::<String>::new()));
    let terminated_cb = Arc::clone(&terminated);
    let target = Target::new(Arc::new(move |invocation| {
        if target_down_cb.load(std::sync::atomic::Ordering::SeqCst) {
            return Reply::Answer(Response::Refused {
                reason: wire::Refusal::Capacity,
            });
        }
        let id = invocation.params["processId"]
            .as_str()
            .unwrap_or("")
            .to_owned();
        match invocation.method.as_str() {
            "process/start" if id == "ambiguous-start" => Reply::Answer(Response::Operation {
                outcome: Outcome::Unknown,
            }),
            "process/start" => completed(json!({"result": {}})),
            "process/terminate" => {
                terminated_cb.lock().insert(id);
                completed(json!({"result": {}}))
            }
            "process/read" if id == "ambiguous-start" => completed(
                json!({"error": {"code": -32602, "message": format!("unknown process id {id}")}}),
            ),
            "process/read" => {
                let closed = terminated_cb.lock().contains(&id);
                completed(json!({"result": {"chunks": [], "exited": closed, "closed": closed}}))
            }
            _ => completed(json!({"result": {}})),
        }
    }));
    let l = ledger(&target.client, Some(path));
    l.begin_turn("turn-1");
    assert!(
        target
            .client
            .relay("process/start".into(), start("still-running"))
            .await
            .get("result")
            .is_some()
    );
    let ambig = target
        .client
        .relay("process/start".into(), start("ambiguous-start"))
        .await;
    assert_eq!(
        ambig.pointer("/error/data/outcome"),
        Some(&json!("unknown"))
    );

    target_down.store(true, std::sync::atomic::Ordering::SeqCst);
    target.client.finish_turn("turn-1").unwrap().await;
    assert_eq!(l.live().len(), 2);

    target_down.store(false, std::sync::atomic::Ordering::SeqCst);
    target.client.reconcile_fenced_processes();
    eventually(|| !l.live().iter().any(|p| p == "still-running")).await;
    // Wait briefly to confirm ambiguous-start is NOT erroneously retired by E1 unknown-process.
    tokio::time::sleep(Duration::from_millis(100)).await;
    assert_eq!(l.live(), vec!["ambiguous-start"]);
}

#[tokio::test]
async fn reconcile_fenced_processes_bounds_concurrency_and_preserves_foreground_slots() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target_down = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let target_down_cb = Arc::clone(&target_down);

    let target = Target::new(Arc::new(move |invocation| {
        if target_down_cb.load(std::sync::atomic::Ordering::SeqCst)
            && invocation.method != "process/start"
        {
            return Reply::Answer(Response::Refused {
                reason: wire::Refusal::Capacity,
            });
        }
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {}})),
            "process/read" => Reply::Hold,
            "fs/readFile" => completed(json!({"result": {"dataBase64": ""}})),
            _ => completed(json!({"result": {}})),
        }
    }));

    let l = ledger(&target.client, Some(path));
    l.begin_turn("turn-1");
    for i in 0..8 {
        assert!(
            target
                .client
                .relay("process/start".into(), start(&format!("bg-{i}")))
                .await
                .get("result")
                .is_some()
        );
    }
    target_down.store(true, std::sync::atomic::Ordering::SeqCst);
    target.client.finish_turn("turn-1").unwrap().await;
    assert_eq!(l.live().len(), 8);

    // Reconnect and start a new turn while 8 old processes reconcile.
    target_down.store(false, std::sync::atomic::Ordering::SeqCst);
    l.begin_turn("turn-2");
    target.client.reconcile_fenced_processes();

    eventually(|| target.held.lock().len() == 2).await;
    tokio::time::sleep(Duration::from_millis(60)).await;
    assert_eq!(
        target.held.lock().len(),
        2,
        "reconciliation concurrency must stay capped at RECONCILE_MAX_CONCURRENCY (2)"
    );
    // Foreground turn call still succeeds immediately without transport capacity refusal.
    let fg = target
        .client
        .invoke("fs/readFile".into(), json!({"path": "file:///tmp/a"}))
        .await;
    assert!(
        fg.is_ok(),
        "foreground call must never be starved by reconciliation"
    );

    // Release held probes wave by wave until all 8 retire.
    while !l.live().is_empty() {
        let batch: Vec<_> = target.held.lock().drain(..).collect();
        for req in batch {
            answer(
                &target.client,
                req,
                Response::Operation {
                    outcome: Outcome::Completed {
                        reply: json!({"result": {"chunks": [], "exited": true, "closed": true}}),
                    },
                },
            );
        }
        tokio::time::sleep(Duration::from_millis(10)).await;
    }
    assert!(l.live().is_empty());
}

#[tokio::test]
async fn foreground_terminate_joins_active_reconciliation_without_duplicate_terminate() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let closed_flag = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let closed_cb = Arc::clone(&closed_flag);

    let target = Target::new(Arc::new(move |invocation| {
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {}})),
            "process/terminate" => Reply::Hold,
            "process/read" => {
                let is_closed = closed_cb.load(std::sync::atomic::Ordering::SeqCst);
                completed(
                    json!({"result": {"chunks": [], "exited": is_closed, "closed": is_closed}}),
                )
            }
            _ => completed(json!({"result": {}})),
        }
    }));

    let l = ledger(&target.client, Some(path));
    l.begin_turn("turn-1");
    assert!(
        target
            .client
            .relay("process/start".into(), start("shared-p1"))
            .await
            .get("result")
            .is_some()
    );
    // Fence turn-1 before teardown runs, simulating a reconnect in that window.
    let _ = l.fence(Some("turn-1"));
    target.client.reconcile_fenced_processes();
    eventually(|| target.held.lock().len() == 1).await;

    // Now foreground settle_all runs while reconciliation's process/terminate is held.
    let settle_client = Arc::clone(&target.client);
    let settle_task = tokio::spawn(async move {
        settle_client.settle_all().await;
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    let terminate_count = target
        .log()
        .iter()
        .filter(|entry| entry.starts_with("process/terminate "))
        .count();
    assert_eq!(
        terminate_count, 1,
        "foreground teardown must join the active reconciliation task instead of duplicating process/terminate"
    );

    closed_flag.store(true, std::sync::atomic::Ordering::SeqCst);
    let req = target.held.lock().remove(0);
    answer(
        &target.client,
        req,
        Response::Operation {
            outcome: Outcome::Completed {
                reply: json!({"result": {}}),
            },
        },
    );
    settle_task.await.unwrap();
    assert!(l.live().is_empty());
    let final_terminates = target
        .log()
        .iter()
        .filter(|entry| entry.starts_with("process/terminate "))
        .count();
    assert_eq!(final_terminates, 1);
}

#[tokio::test]
async fn in_flight_start_at_sigterm_cutoff_parks_once_and_failed_persist_retries_same_sequence() {
    let dir = tempfile::tempdir().unwrap();
    let ledger_dir = dir.path().join("state");
    std::fs::create_dir_all(&ledger_dir).unwrap();
    let path = ledger_dir.join("ledger.json");

    let target = Target::new(Arc::new(move |invocation| {
        match invocation.method.as_str() {
            "process/start" => Reply::Hold,
            _ => completed(json!({"result": {}})),
        }
    }));
    let l = ledger(&target.client, Some(path));
    let emitted = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let emitted_cb = Arc::clone(&emitted);
    l.set_observer(Box::new(move |method, seq| {
        emitted_cb.lock().push((method.to_owned(), seq));
    }));

    // 1. Start a process whose reply stays pending when inner & outer cutoffs fire.
    l.begin_turn("turn-1");
    let client_for_start = Arc::clone(&target.client);
    let _pending_start = tokio::spawn(async move {
        let _ = client_for_start
            .relay("process/start".into(), start("in-flight-p1"))
            .await;
    });
    eventually(|| l.live().iter().any(|p| p == "in-flight-p1")).await;

    assert!(
        l.mark_unresolved_effects_uncertain(),
        "inner SIGTERM cutoff must park the pending start once"
    );
    assert!(
        !l.mark_unresolved_effects_uncertain(),
        "outer exit cutoff must not emit a duplicate uncertainty for the same pending start"
    );
    assert_eq!(emitted.lock().len(), 1);

    // 2. Simulate transient ledger write failure on a second process, then storage recovery
    //    before the final cutoff: cutoff retries persisting the SAME sequence without bumping.
    let dir2 = tempfile::tempdir().unwrap();
    let state_dir2 = dir2.path().join("state");
    std::fs::create_dir_all(&state_dir2).unwrap();
    let path2 = state_dir2.join("ledger.json");
    let target2 = Target::new(Arc::new(move |invocation| {
        match invocation.method.as_str() {
            "process/start" => completed(json!({"result": {}})),
            _ => completed(json!({"result": {}})),
        }
    }));
    let l2 = ledger(&target2.client, Some(path2.clone()));
    let emitted2 = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let emitted2_cb = Arc::clone(&emitted2);
    l2.set_observer(Box::new(move |method, seq| {
        emitted2_cb.lock().push((method.to_owned(), seq));
    }));
    l2.begin_turn("turn-1");
    assert!(
        target2
            .client
            .relay("process/start".into(), start("persist-retry-p1"))
            .await
            .get("result")
            .is_some()
    );
    let backup_bytes = std::fs::read(&path2).unwrap();
    std::fs::remove_dir_all(&state_dir2).unwrap();
    std::fs::write(&state_dir2, b"blocker").unwrap();

    assert!(l2.mark_termination_uncertain_if_tracked("persist-retry-p1", 1));
    assert_eq!(emitted2.lock().len(), 1);
    let seq_on_fail = emitted2.lock()[0].1;
    assert_ne!(seq_on_fail, 0);
    assert!(
        !path2.exists(),
        "persist must have failed while directory was blocked"
    );

    // Storage recovers before final cutoff.
    std::fs::remove_file(&state_dir2).unwrap();
    std::fs::create_dir_all(&state_dir2).unwrap();
    std::fs::write(&path2, backup_bytes).unwrap();

    assert!(
        !l2.mark_unresolved_effects_uncertain(),
        "cutoff retry persists the same sequence without emitting a second error"
    );
    assert_eq!(emitted2.lock().len(), 1);
    let persisted: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path2).unwrap()).unwrap();
    assert_eq!(
        persisted["uncertain_sequence"].as_u64(),
        Some(seq_on_fail),
        "recovered cutoff retry must durably persist the exact original sequence"
    );
}

#[tokio::test]
async fn reopen_preserves_cutoff_covered_sequence_without_advancing_and_late_relay_dedups() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => Reply::Hold,
        _ => completed(json!({"result": {}})),
    }));
    let l = ledger(&target.client, Some(path.clone()));
    let emitted = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let emitted_cb = Arc::clone(&emitted);
    l.set_observer(Box::new(move |method, seq| {
        emitted_cb.lock().push((method.to_owned(), seq));
    }));

    l.begin_turn("turn-1");
    let c = Arc::clone(&target.client);
    let start_task =
        tokio::spawn(async move { c.relay("process/start".into(), start("cutoff-p1")).await });
    eventually(|| l.live().iter().any(|p| p == "cutoff-p1")).await;

    // Inner SIGTERM cutoff covers cutoff-p1 and its in-flight start obligation.
    assert!(l.mark_unresolved_effects_uncertain());
    assert_eq!(emitted.lock().len(), 1);
    let cutoff_seq = l.uncertain_sequence();
    assert!(cutoff_seq > 0);

    // Late unknown result for that exact in-flight start must NOT bump the sequence again.
    let req = target.held.lock().remove(0);
    answer(
        &target.client,
        req,
        Response::Operation {
            outcome: Outcome::Unknown,
        },
    );
    let _ = start_task.await.unwrap();
    assert_eq!(
        emitted.lock().len(),
        1,
        "late relay settlement for a cutoff-covered obligation must not emit a duplicate error"
    );
    assert_eq!(l.uncertain_sequence(), cutoff_seq);

    // Reopening the ledger after cutoff must retain the exact cutoff sequence
    // instead of minting a fresh sequence that invalidates an owner ack.
    drop(l);
    let reopened = Ledger::open("session", Some(path)).unwrap();
    assert_eq!(
        reopened.uncertain_effect().as_deref(),
        Some("process/terminate")
    );
    assert_eq!(
        reopened.uncertain_sequence(),
        cutoff_seq,
        "reopening a cutoff-covered ledger must preserve the exact cutoff sequence"
    );
}

#[tokio::test]
async fn extension_settlement_and_cutoff_never_double_publish_in_either_order() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let ledger = Ledger::open("session", Some(path)).unwrap();
    let seen = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let seen_obs = Arc::clone(&seen);
    ledger.set_observer(Box::new(move |method, seq| {
        seen_obs.lock().push((method.to_owned(), seq));
    }));
    ledger.begin_turn("turn-1");

    // Order A: user-MCP pending call settles as uncertain BEFORE cutoff while guard is still live.
    let admitted = ledger.admit_call().unwrap();
    let ob_id = admitted.obligation_id();
    let call_id = "0123456789abcdef0123456789abcdef".to_owned();
    ledger.record_pending_call(&call_id).unwrap();
    let _guard = ledger.guard_call(admitted);
    ledger.convert_pending_calls_to_uncertain(&[(call_id, Some(ob_id))]);
    assert_eq!(seen.lock().len(), 1);
    assert!(
        !ledger.mark_unresolved_effects_uncertain(),
        "cutoff must not re-publish an extension obligation already settled by sentinel conversion"
    );
    assert_eq!(seen.lock().len(), 1);
    drop(_guard);

    // Order B: legacy extension call settles via mark_obligation_uncertain AFTER cutoff.
    let admitted2 = ledger.admit_call().unwrap();
    let ob_id2 = admitted2.obligation_id();
    let _guard2 = ledger.guard_call(admitted2);
    assert!(ledger.mark_unresolved_effects_uncertain());
    assert_eq!(seen.lock().len(), 2);
    ledger.mark_obligation_uncertain(Some(ob_id2), "tools/call");
    assert_eq!(
        seen.lock().len(),
        2,
        "late legacy MaybeSent settlement must not re-publish after cutoff covered its obligation"
    );
    drop(_guard2);
}

#[tokio::test]
async fn closed_if_confirmed_prunes_covered_processes_and_drain_receipt_deduplicates_unknown() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("ledger.json");
    let target = Target::new(Arc::new(|invocation| match invocation.method.as_str() {
        "process/start" => completed(json!({"result": {"processId": "p-prune"}})),
        "process/read" => completed(json!({
            "error": {"code": -32001, "message": "unknown process id p-prune"}
        })),
        _ => completed(json!({"result": {}})),
    }));
    let ledger = ledger(&target.client, Some(path.clone()));
    let seen = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let seen_obs = Arc::clone(&seen);
    ledger.set_observer(Box::new(move |method, seq| {
        seen_obs.lock().push((method.to_owned(), seq));
    }));
    ledger.begin_turn("turn-1");
    target
        .client
        .relay("process/start".into(), start("p-prune"))
        .await;
    assert!(ledger.mark_termination_uncertain_if_tracked("p-prune", 1));
    assert_eq!(seen.lock().len(), 1);
    let _ = target
        .client
        .relay(
            "process/read".into(),
            json!({"processId": "p-prune", "afterSeq": null, "maxBytes": 1, "waitMs": 0}),
        )
        .await;
    let on_disk: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).unwrap()).unwrap();
    assert!(
        on_disk.get("active_processes").is_none(),
        "active_processes must be empty after confirmed closure"
    );
    assert!(
        on_disk.get("covered_processes").is_none(),
        "covered_processes must be pruned by closed_if_confirmed"
    );

    let weak = Arc::downgrade(&target.client);
    target
        .client
        .relays
        .set_obligation_recorder(Box::new(move |effects| {
            if let Some(client) = weak.upgrade() {
                client.unread_obligations(effects);
            }
        }));
    let admitted = ledger.admit_call().unwrap();
    let ob_id = admitted.obligation_id();
    let _guard = ledger.guard_call(admitted);
    ledger.mark_obligation_uncertain(Some(ob_id), "fs/writeFile");
    assert_eq!(seen.lock().len(), 2);
    target.client.relays.begin_drain();
    target
        .client
        .relays
        .written_obligation(Some(ob_id), &["fs/writeFile"]);
    // Drop the settlement guard BEFORE forcing drain receipts, matching the
    // production relay order where Done drops right after delivered().
    drop(_guard);
    target.client.relays.forced();
    assert_eq!(
        seen.lock().len(),
        2,
        "forced drain receipt after guard settlement must still deduplicate"
    );
}

#[tokio::test]
async fn foreground_terminate_honors_cancellation_when_transport_queue_is_full() {
    let target = Target::new(Arc::new(|invocation| {
        if invocation.method == "process/start" {
            completed(json!({"result": {}}))
        } else {
            Reply::Hold
        }
    }));
    let l = ledger(&target.client, None);
    l.begin_turn("turn-1");
    assert!(
        target
            .client
            .relay("process/start".into(), start("full-q-proc"))
            .await
            .get("result")
            .is_some()
    );
    let _ = l.fence(Some("turn-1"));

    // Saturate all MAX_PENDING - 1 Invoke slots so foreground terminate hits
    // LocalUnadmitted continuously.
    let mut fillers = Vec::new();
    for i in 0..(MAX_PENDING - 1) {
        let client = Arc::clone(&target.client);
        fillers.push(tokio::spawn(async move {
            let _ = client
                .invoke("fs/readFile".into(), json!({"path": format!("/f{i}")}))
                .await;
        }));
    }
    eventually(|| target.held.lock().len() == MAX_PENDING - 1).await;

    let (cancel_tx, mut cancel_rx) = tokio::sync::watch::channel(false);
    let term_client = Arc::clone(&target.client);
    let term_ledger = Arc::clone(&l);
    let generation = l
        .live()
        .into_iter()
        .find(|p| p == "full-q-proc")
        .map(|_| 1_u64)
        .unwrap();
    let term_task = tokio::spawn(async move {
        let reserve = std::sync::atomic::AtomicUsize::new(0);
        term_client
            .run_terminate_attempt(
                &term_ledger,
                "full-q-proc",
                generation,
                Duration::from_secs(5),
                &reserve,
                &mut cancel_rx,
            )
            .await
    });
    tokio::time::sleep(Duration::from_millis(60)).await;
    cancel_tx.send_replace(true);
    tokio::time::timeout(Duration::from_millis(500), term_task)
        .await
        .expect("foreground terminate must yield and honor cancellation when queue is full")
        .unwrap();
    for f in fillers {
        f.abort();
    }
}

#[tokio::test]
async fn missing_observe_keeps_prior_dispatch_sticky_and_preserves_terminate_op() {
    let (notify, mut notified) = mpsc::unbounded_channel();
    let client = Client::new("session".into(), "worker".into(), binding(), notify);
    let l = ledger(&client, None);
    l.begin_turn("turn-1");

    // Pre-populate a tracked process with a saved terminate_op, then fill all
    // but 1 transport slot so the overtaking Observe runs, receives Missing,
    // and the fallback Invoke hits local capacity refusal!
    let client_for_task = Arc::clone(&client);
    let observed_missing = Arc::new(std::sync::atomic::AtomicBool::new(false));
    let observed_flag = Arc::clone(&observed_missing);
    let filler_client = Arc::clone(&client);
    let task = tokio::spawn(async move {
        let mut observe_reqs = Vec::new();
        while notified.recv().await.is_some() {
            for frame in client_for_task.frames(false) {
                client_for_task.sending(&frame);
                let Frame::ExecutionRequest { request } = frame else {
                    continue;
                };
                let request = *request;
                match &request.command {
                    Command::Invoke { invocation, .. } if invocation.method == "process/start" => {
                        answer(
                            &client_for_task,
                            request,
                            Response::Operation {
                                outcome: Outcome::Completed {
                                    reply: json!({"result": {}}),
                                },
                            },
                        );
                    }
                    Command::Observe { .. } => {
                        observe_reqs.push(request);
                        if !observed_flag.swap(true, std::sync::atomic::Ordering::SeqCst) {
                            // Occupy the single remaining slot before answering
                            // Missing so the fallback Invoke hits MAX_PENDING.
                            let c = Arc::clone(&filler_client);
                            tokio::spawn(async move {
                                let _ = c
                                    .invoke("fs/readFile".into(), json!({"path": "/fill"}))
                                    .await;
                            });
                            tokio::time::sleep(Duration::from_millis(20)).await;
                            let req = observe_reqs.remove(0);
                            answer(
                                &client_for_task,
                                req,
                                Response::Operation {
                                    outcome: Outcome::Missing,
                                },
                            );
                        }
                    }
                    _ => {}
                }
            }
        }
    });

    assert!(
        client
            .relay("process/start".into(), start("overtake-proc"))
            .await
            .get("result")
            .is_some()
    );
    let (op_id, first_observe, first_fallback) = l.begin_terminate_op("overtake-proc", 1).unwrap();
    assert!(!first_observe);
    assert!(first_fallback);
    let (op_id_2, second_observe, second_fallback) =
        l.begin_terminate_op("overtake-proc", 1).unwrap();
    assert_eq!(op_id_2, op_id);
    assert!(second_observe);
    assert!(second_fallback);

    // Fill MAX_PENDING - 1 slots so Observe fits, then the relay spawns 1 more
    // filler right before returning Outcome::Missing.
    let mut fillers = Vec::new();
    for i in 0..(MAX_PENDING - 1) {
        let c = Arc::clone(&client);
        fillers.push(tokio::spawn(async move {
            let _ = c
                .invoke("fs/readFile".into(), json!({"path": format!("/hold{i}")}))
                .await;
        }));
    }
    tokio::time::sleep(Duration::from_millis(40)).await;

    let reserve = std::sync::atomic::AtomicUsize::new(0);
    let err = client
        .invoke_operation_with_reserve(
            op_id.clone(),
            "process/terminate".into(),
            json!({"processId": "overtake-proc"}),
            &reserve,
            true,
            true,
        )
        .await
        .expect_err("fallback invoke must fail locally when queue saturated");
    assert_eq!(
        err,
        invoke::InvokeError::LocalAfterPriorDispatch,
        "Outcome::Missing must keep prior-dispatch uncertainty sticky"
    );
    let (kept_op, kept_observe, kept_fallback) = l.begin_terminate_op("overtake-proc", 1).unwrap();
    assert_eq!(kept_op, op_id);
    assert!(kept_observe);
    assert!(kept_fallback);

    task.abort();
    for f in fillers {
        f.abort();
    }
}

#[tokio::test]
async fn relay_guarded_unknown_marks_already_settled_without_double_relay_recording() {
    let target = Target::new(Arc::new(|_| Reply::Hold));
    let l = ledger(&target.client, None);
    let seen = Arc::new(Mutex::new(Vec::<(String, u64)>::new()));
    let seen_cb = Arc::clone(&seen);
    l.set_observer(Box::new(move |method, seq| {
        seen_cb.lock().push((method.to_owned(), seq));
    }));
    l.begin_turn("turn-1");

    let client = Arc::clone(&target.client);
    let write_task = tokio::spawn(async move {
        client
            .relay_guarded(
                "fs/writeFile".into(),
                json!({"path": "/target/a.txt", "contentBase64": ""}),
                1,
            )
            .await
    });
    eventually(|| target.held.lock().len() == 1).await;
    let req = target.held.lock().remove(0);
    answer(
        &target.client,
        req,
        Response::Refused {
            reason: wire::Refusal::Capacity,
        },
    );
    let (reply, guard, ack) = write_task.await.unwrap();
    assert_eq!(ack, relay::AckState::AlreadySettled);
    assert_eq!(
        reply.pointer("/error/data/outcome"),
        Some(&json!("unknown"))
    );
    drop(guard);
    assert_eq!(seen.lock().len(), 1);
}
