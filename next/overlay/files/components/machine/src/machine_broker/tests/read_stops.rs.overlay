// Exercise the broker, including the paths that bypass normal disconnection.
use super::*;
use crate::managed_calls::{host::CallHost, protocol::Grant};
use serde_json::{Value, json};
use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};

#[derive(Debug)]
enum End {
    Stop,
    Disconnect,
    Exit,
    Turn,
    CancelTurn,
    Heartbeat,
}

async fn check(end: End) {
    let (mut broker, _, _rx) = reconnecting_worker_fixture();
    let root = tempfile::tempdir().unwrap();
    let host = CallHost::new(root.path()).unwrap();
    broker.read_stops = host.read_stops();
    let (tx, mut rx) = mpsc::unbounded_channel();
    let line = host.attach(tx.clone());
    let id = "sess-1";
    host.install_on(
        &Grant {
            grant_id: format!("g-{:064x}-{:032x}", 1, 2),
            parent_session_id: id.into(),
            agent_api: true,
            agent_actions: true,
            mcp: false,
        },
        &tx,
    )
    .unwrap();
    let wiring: Value =
        serde_json::from_slice(&std::fs::read(host.context_path(id).unwrap()).unwrap()).unwrap();
    let mut client = tokio::net::UnixStream::connect(wiring["socket"].as_str().unwrap())
        .await
        .unwrap();
    let request =
        json!({"schema":1,"capability":wiring["capability"],"action":{"kind":"agent_status"}});
    client
        .write_all(format!("{request}\n").as_bytes())
        .await
        .unwrap();
    assert!(
        tokio::time::timeout(Duration::from_secs(2), rx.recv())
            .await
            .unwrap()
            .is_some()
    );
    drop(line);
    {
        let mut workers = broker.workers.lock();
        let worker = workers.get_mut(id).unwrap();
        worker.welcomed = true;
        let s = &mut worker.snapshot;
        s.current_turn_id = Some("turn".into());
        s.state = WorkerState::Busy;
        s.supports_current_turn = true;
        s.delivery_controls.version =
            crate::runtime_wire::DRAINING_CURRENT_TURN_DELIVERY_CONTROLS_VERSION;
    }
    match end {
        End::Heartbeat => assert_eq!(
            broker
                .take_stale_workers(Duration::ZERO, Duration::ZERO)
                .isolated
                .len(),
            1
        ),
        End::Stop => broker.route_worker(
            id,
            WorkerCommand::Stop {
                command_id: "stop".into(),
            },
        ),
        End::Disconnect => assert!(broker.remove_worker(id, 1).is_some()),
        End::Exit => {
            broker.update_from_event(
                id,
                1,
                100,
                &RuntimeEvent::Status {
                    state: WorkerState::Exited,
                    detail: None,
                },
            );
        }
        End::Turn => {
            broker.update_from_event(
                id,
                1,
                100,
                &RuntimeEvent::TurnEnded {
                    usage: None,
                    turn_id: "turn".into(),
                    stop_reason: "end_turn".into(),
                },
            );
        }
        End::CancelTurn => assert!(broker.route_current_turn(
            id,
            WorkerCommand::CancelTurn {
                command_id: "cancel".into(),
                target: crate::runtime_wire::DeliveryTarget {
                    worker_epoch: "epoch-1".into(),
                    turn_id: "turn".into()
                },
                cmid: "stop".into()
            }
        )),
    }
    let mut answer = String::new();
    tokio::time::timeout(
        Duration::from_secs(1),
        BufReader::new(client).read_line(&mut answer),
    )
    .await
    .unwrap_or_else(|_| panic!("{end:?} kept read waiting"))
    .unwrap();
    assert_eq!(
        serde_json::from_str::<Value>(&answer).unwrap()["state"],
        "error"
    );
}

#[tokio::test]
async fn stop_ends_reads() {
    check(End::Stop).await;
}
#[tokio::test]
async fn disconnect_ends_reads() {
    check(End::Disconnect).await;
}
#[tokio::test]
async fn exit_ends_reads() {
    check(End::Exit).await;
}
#[tokio::test]
async fn turn_ends_reads() {
    check(End::Turn).await;
}
#[tokio::test]
async fn cancel_turn_ends_reads() {
    check(End::CancelTurn).await;
}
#[tokio::test]
async fn heartbeat_ends_reads() {
    check(End::Heartbeat).await;
}
