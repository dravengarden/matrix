use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{
        fixtures::session,
        preferences::faults::KILL_AT,
        subagents::{
            SettleSubagentTurn, SubagentState, SubagentTurnState, completion_id_for_subagent_turn,
        },
    },
};
use std::{fs, os::unix::process::ExitStatusExt as _, process::Command};

async fn open(dir: &Path, name: &str) -> Store {
    let url = format!("sqlite://{}?mode=rwc", dir.join(name).display());
    Store::connect(&url, dir.join("artifacts")).await.unwrap()
}

async fn start(dir: &Path) -> Store {
    fs::create_dir(dir.join("home")).unwrap();
    fs::write(dir.join("floor"), r#"{"schema":1,"readerSchema":1032}"#).unwrap();
    let store = open(dir, "main").await;
    store.migrate().await.unwrap();
    store.insert_session(&session("parent")).await.unwrap();
    store
        .locate_swarm_workers(Some(dir.join("home")))
        .await
        .unwrap();
    store
}

fn seed(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("main")).unwrap();
    db.execute_batch(
        "INSERT INTO subagent_sessions
        (subagent_id,parent_session_id,child_session_id,operation_id,args_hash,owner_user_id,
        provider_account_id,runtime_machine_id,target_machine_id,type_name,role,workspace_mode,
        enable_write_tools,state,cleanup_state,created_at_ms,updated_at_ms)
        VALUES('w','parent','child','op','hash','owner','account','runtime','target','worker',
        'review','share',1,'running','unconfirmed',1,1);
        INSERT INTO subagent_turns(subagent_id,turn_seq,operation_id,args_hash,prompt_preview,state,
        created_at_ms,delivery_worker_epoch,delivery_turn_id,delivery_cmid)
        VALUES('w',1,'op','hash','prompt','running',1,'epoch','turn','subagent-turn:w:1');",
    )
    .unwrap();
    db
}

fn ledger(dir: &Path) -> Ledger {
    Ledger::start(
        HomeWriter::open(
            &dir.join("home"),
            10,
            1024,
            Startup::Live,
            RecoveryEvidence {
                deleted: &[],
                revoked: &[],
            },
        )
        .unwrap(),
    )
}

async fn move_in(store: &Store, dir: &Path, ledger: &Ledger) {
    store
        .move_workers(
            &dir.join("home"),
            ledger,
            &dir.join("floor"),
            &[Workers::FORMAT],
        )
        .await
        .unwrap();
}

fn settle(generation: i64) -> SettleSubagentTurn {
    SettleSubagentTurn {
        subagent_id: "w".into(),
        expected_turn_seq: 1,
        next_session_state: SubagentState::Idle,
        turn_state: SubagentTurnState::Completed,
        report: Some("done".into()),
        error: None,
        notice_text: Some("finished".into()),
        current_parent_clear_generation: generation,
        now_ms: 8,
    }
}

async fn step(store: &Store, command: &str, change: Delivery) -> bool {
    store
        .swarm_worker_notice(
            "parent".into(),
            0,
            completion_id_for_subagent_turn("w", 1),
            command.into(),
            change,
            10,
        )
        .await
        .unwrap()
}

#[tokio::test]
async fn guarded_round_trip_preserves_delivery_and_cancellation() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    let db = seed(dir);
    let before = store.swarm_workers().await.unwrap();
    let ledger = ledger(dir);
    assert!(
        store
            .move_swarm_workers(&dir.join("home"), &ledger, &dir.join("floor"))
            .await
            .is_err()
    );
    assert!(store.moved_mark::<Workers>().await.unwrap().is_none());
    move_in(&store, dir, &ledger).await;
    let view = store.swarm_workers().await.unwrap();
    assert_eq!(before, view);
    assert_eq!(
        view.capacity("runtime"),
        Capacity {
            active: 1,
            total: 1,
            progressing: true
        }
    );
    assert_eq!(view.capacity("target"), Capacity::default());
    assert_eq!(view.for_revocation("account").len(), 1);
    assert!(view.for_revocation("other").is_empty());
    let target = view.turn("w", 1).unwrap().stop_target().unwrap();
    for (op, epoch, ok) in [
        ("a", "stale", false),
        ("a", "epoch", true),
        ("b", "epoch", false),
    ] {
        let request = Cancellation::Request {
            target: SubagentStopTarget {
                delivery_worker_epoch: epoch.into(),
                ..target.clone()
            },
            operation: op.into(),
            now: 4,
        };
        assert_eq!(
            store
                .swarm_worker_cancel("parent".into(), "w".into(), request)
                .await
                .unwrap()
                .is_some(),
            ok
        );
    }
    let outcome = Cancellation::Outcome {
        child: "child".into(),
        command: cancel_command_id("parent", "w", 1, "a"),
        outcome: "accepted".into(),
        error: None,
    };
    let turn = store
        .swarm_worker_cancel("parent".into(), "w".into(), outcome)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(turn.cancel_state.as_deref(), Some("accepted"));
    store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
    assert!(step(&store, "cmd", Delivery::Claim).await);
    assert!(!step(&store, "cmd", Delivery::Claim).await);
    assert!(!step(&store, "other", Delivery::Accepted(7)).await);
    assert!(step(&store, "cmd", Delivery::Epoch("epoch".into())).await);
    assert!(step(&store, "cmd", Delivery::Accepted(7)).await);
    for table in rows::MAIN {
        // The notice in main is absent, so test its INSERT fence directly too.
        let statement = format!("INSERT INTO {table} DEFAULT VALUES");
        assert!(
            db.execute(&statement, [])
                .unwrap_err()
                .to_string()
                .contains("have moved")
        );
    }
    assert!(
        db.execute("UPDATE subagent_turns SET report='wrong'", [])
            .is_err()
    );
    assert!(db.execute("DELETE FROM subagent_sessions", []).is_err());
    let after = store.swarm_workers().await.unwrap();
    assert_eq!(
        after.turn("w", 1).unwrap().cancel_state.as_deref(),
        Some("settled")
    );
    assert_eq!(after.notices("parent").next().unwrap().echo_seq, Some(7));
    assert_eq!(after.capacity("runtime").active, 0);
    store.return_swarm_workers().await.unwrap();
    assert_eq!(after, store.swarm_workers().await.unwrap());
    move_in(&store, dir, &ledger).await;
    assert!(!step(&store, "new", Delivery::Claim).await);
    assert!(step(&store, "cmd", Delivery::Consumed).await);
}

#[tokio::test]
async fn stale_main_and_wrong_empty_ledger_refuse_access() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    let db = Connection::open(dir.join("main")).unwrap();
    db.execute("VACUUM INTO ?", [dir.join("old").to_str().unwrap()])
        .unwrap();
    let home = dir.join("home");
    let ledger = ledger(dir);
    move_in(&store, dir, &ledger).await;
    let old = open(dir, "old").await;
    assert!(old.locate_swarm_workers(Some(home.clone())).await.is_err());
    assert!(old.swarm_workers().await.is_err());
    store.return_swarm_workers().await.unwrap();
    old.set_moved_mark::<Workers>(Some("moving:unrelated"))
        .await
        .unwrap();
    assert!(old.locate_swarm_workers(Some(home)).await.is_err());
    assert!(old.swarm_workers().await.is_err());
    assert_eq!(
        old.moved_mark::<Workers>().await.unwrap().as_deref(),
        Some("moving:unrelated")
    );
}

#[tokio::test]
async fn a_clear_withholds_the_notice() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    seed(dir);
    move_in(&store, dir, &ledger(dir)).await;
    store.settle_swarm_worker(settle(1)).await.unwrap().unwrap();
    assert_eq!(
        store
            .swarm_workers()
            .await
            .unwrap()
            .notices("parent")
            .count(),
        0
    );
}

const CHILD: &str = "MATRIX_TEST_WORKER_MOVE";

#[tokio::test]
async fn crash_at_each_commit() {
    if let Some(dir) = std::env::var_os(CHILD) {
        let dir = PathBuf::from(dir);
        if dir.join("main").exists() {
            let store = open(&dir, "main").await;
            store
                .locate_swarm_workers(Some(dir.join("home")))
                .await
                .unwrap();
            store.connect_swarm_workers(&ledger(&dir)).await.unwrap();
            store.return_swarm_workers().await.unwrap();
        } else {
            let store = start(&dir).await;
            seed(&dir);
            move_in(&store, &dir, &ledger(&dir)).await;
        }
        return;
    }
    let (_, module) = module_path!().split_once("::").unwrap();
    for back in [false, true] {
        let first = if back {
            vec!["before the main commit", "after the main commit"]
        } else {
            vec![
                "before the mark",
                "between the first marks",
                "after the mark",
            ]
        };
        let points = first.into_iter().chain([
            "before the ledger commit",
            "after the ledger commit",
            "before the end is noted",
            "between the last marks",
            "after the end is noted",
        ]);
        let mut committed = false;
        for point in points {
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            if back {
                let store = start(dir).await;
                seed(dir);
                move_in(&store, dir, &ledger(dir)).await;
                store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
                assert!(step(&store, "cmd", Delivery::Claim).await);
            }
            let output = Command::new(std::env::current_exe().unwrap())
                .args([
                    "--exact",
                    &format!("{module}::crash_at_each_commit"),
                    "--nocapture",
                ])
                .env(CHILD, dir)
                .env(KILL_AT, point)
                .output()
                .unwrap();
            assert_eq!(
                output.status.signal(),
                Some(9),
                "{back} {point} {}",
                String::from_utf8_lossy(&output.stderr)
            );
            committed |= point == "after the ledger commit";
            let store = open(dir, "main").await;
            store
                .locate_swarm_workers(Some(dir.join("home")))
                .await
                .unwrap();
            assert_eq!(
                store.worker_place().await.unwrap().home().is_some(),
                committed != back,
                "{point}"
            );
            let view = store.swarm_workers().await.unwrap();
            assert_eq!(view.for_revocation("account").len(), 1);
            if back {
                assert_eq!(
                    view.notices("parent")
                        .next()
                        .unwrap()
                        .dispatch_command_id
                        .as_deref(),
                    Some("cmd")
                );
                let ledger = ledger(dir);
                store.connect_swarm_workers(&ledger).await.unwrap();
                move_in(&store, dir, &ledger).await;
                assert!(!step(&store, "retry", Delivery::Claim).await);
            } else {
                assert_eq!(
                    view.turn("w", 1).unwrap().delivery_turn_id.as_deref(),
                    Some("turn")
                );
            }
        }
    }
}
