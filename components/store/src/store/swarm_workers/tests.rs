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

fn parents() -> std::collections::BTreeSet<String> {
    ["parent".to_owned()].into()
}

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

const SEED: &str = "INSERT INTO subagent_sessions
        (subagent_id,parent_session_id,child_session_id,operation_id,args_hash,owner_user_id,
        provider_account_id,runtime_machine_id,target_machine_id,type_name,role,workspace_mode,
        enable_write_tools,state,cleanup_state,created_at_ms,updated_at_ms)
        VALUES('w','parent','child','op','hash','owner','account','runtime','target','worker',
        'review','share',1,'running','unconfirmed',1,1);
        INSERT INTO subagent_turns(subagent_id,turn_seq,operation_id,args_hash,prompt_preview,state,
        created_at_ms,delivery_worker_epoch,delivery_turn_id,delivery_cmid)
        VALUES('w',1,'op','hash','prompt','running',1,'epoch','turn','subagent-turn:w:1');";

fn seed(dir: &Path) -> Connection {
    let db = Connection::open(dir.join("main")).unwrap();
    db.execute_batch(SEED).unwrap();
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
        .move_domain::<Workers>(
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
#[expect(clippy::too_many_lines, reason = "one round trip, read in order")]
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
    let file = dir.join("main");
    crate::store::preferences::faults::meanwhile_at(
        "after the mark",
        move || {
            let db = Connection::open(&file).unwrap();
            assert!(
                db.execute("DELETE FROM subagent_sessions", [])
                    .unwrap_err()
                    .to_string()
                    .contains("are moving")
            );
        },
        move_in(&store, dir, &ledger),
    )
    .await;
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

#[tokio::test]
async fn both_restore_choices_survive_interruption() {
    use crate::store::ledger_place::choice_tests::{Restored, a_choice_always_works};
    let case = Restored::<Workers> {
        main: |store| {
            Box::pin(async move {
                rows::prepare(store).await?;
                store.insert_session(&session("parent")).await?;
                for statement in SEED.split_terminator(';') {
                    store.execute_for_test(statement).await?;
                }
                let id = completion_id_for_subagent_turn("w", 1);
                let insert = format!(
                    "INSERT INTO subagent_notices
                (completion_id,subagent_id,turn_seq,parent_session_id,clear_generation,
                 state,notice_text,created_at_ms,updated_at_ms)
                VALUES('{id}','w',1,'parent',0,'enqueued','finished',5,5)"
                );
                store.execute_for_test(&insert).await
            })
        },
        later: |tx| {
            let mut rows = Workers::read(tx)?;
            let turn = &mut rows.turns[0];
            turn.cancel_operation_id = Some("cancel".into());
            turn.cancel_requested_at_ms = Some(7);
            turn.cancel_state = Some("accepted".into());
            let update = "UPDATE core_swarm_workers_turns SET entry=?";
            tx.execute(update, [serde_json::to_string(turn)?])?;
            let notice = &mut rows.notices[0];
            assert!(Delivery::Claim.apply(notice, "once", 10));
            assert!(Delivery::Accepted(7).apply(notice, "once", 11));
            let update = "UPDATE core_swarm_workers_notices SET entry=?";
            tx.execute(update, [serde_json::to_string(notice)?])?;
            Ok(())
        },
        with: parents,
        also_reads: &[],
    };
    a_choice_always_works(&case).await;
}

#[tokio::test]
async fn choosing_an_older_copy_does_not_repeat_a_send() {
    use crate::store::ledger_place::Settle;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    seed(dir);
    move_in(&store, dir, &ledger(dir)).await;
    store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
    let before = store.swarm_workers().await.unwrap();
    assert!(step(&store, "once", Delivery::Claim).await);
    let after = store.swarm_workers().await.unwrap();
    let mut only_old = after.clone();
    only_old.notices.clear();
    for (chosen, other) in [(&after, &before), (&before, &only_old)] {
        let mut rows = Workers::join(chosen.clone(), Some(other), &parents()).unwrap();
        assert_eq!(rows.notices[0].state, NoticeDeliveryState::Unknown);
        assert!(!Delivery::Claim.apply(&mut rows.notices[0], "retry", 12));
        assert!(Delivery::Accepted(11).apply(&mut rows.notices[0], "once", 13));
        assert_eq!(rows.notices[0].echo_seq, Some(11));
    }
    let mut joined = Workers::join(before, Some(&after), &parents()).unwrap();
    let notice = &mut joined.notices[0];
    assert_eq!(notice.state, NoticeDeliveryState::Unknown);
    assert_eq!(notice.dispatch_command_id.as_deref(), Some("once"));
    assert!(!Delivery::Claim.apply(notice, "second", 12));
    let evidence = Workers::copy(&joined).unwrap().to_string();
    for private in ["prompt", "finished", "once", "hash"] {
        assert!(!evidence.contains(private));
    }
}

#[tokio::test]
async fn parent_purge_removes_the_three_tables_and_rollback_keeps_them_empty() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    let db = seed(dir);
    db.execute(
        "UPDATE subagent_sessions SET state='killed',cleanup_state='confirmed'",
        [],
    )
    .unwrap();
    db.execute("UPDATE subagent_turns SET state='completed'", [])
        .unwrap();
    db.execute("INSERT INTO subagent_notices
        (completion_id,subagent_id,turn_seq,parent_session_id,clear_generation,state,notice_text,created_at_ms,updated_at_ms)
        VALUES(?,'w',1,'parent',0,'consumed','finished',5,5)",[completion_id_for_subagent_turn("w",1)]).unwrap();
    let ledger = ledger(dir);
    ledger
        .install_core::<crate::session_rows::SessionTables>()
        .unwrap();
    store.delete_session("parent").await.unwrap();
    move_in(&store, dir, &ledger).await;
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 1);
    assert_eq!(store.swarm_workers().await.unwrap().notices.len(), 1);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 1);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    let rows = store.swarm_workers().await.unwrap();
    assert!(rows.sessions.is_empty() && rows.turns.is_empty() && rows.notices.is_empty());
    store.return_swarm_workers().await.unwrap();
    assert_eq!(store.swarm_workers().await.unwrap(), rows);
}

#[tokio::test]
async fn ledger_enforces_the_three_replay_keys() {
    use crate::actor_ledger::WriteClass;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    seed(dir);
    let ledger = ledger(dir);
    move_in(&store, dir, &ledger).await;
    ledger
        .core::<Workers, _>(WriteClass::Control, |tx| {
            for (insert, index) in [
                (
                    "INSERT INTO core_swarm_workers_sessions SELECT 'next',
                json_set(entry,'$.subagent_id','next','$.child_session_id','other')
                FROM core_swarm_workers_sessions",
                    "core_swarm_workers_start_operation",
                ),
                (
                    "INSERT INTO core_swarm_workers_sessions SELECT 'next',
                json_set(entry,'$.subagent_id','next','$.operation_id','another')
                FROM core_swarm_workers_sessions",
                    "core_swarm_workers_child",
                ),
                (
                    "INSERT INTO core_swarm_workers_turns SELECT id,2,
                json_set(entry,'$.turn_seq',2) FROM core_swarm_workers_turns",
                    "core_swarm_workers_turn_operation",
                ),
            ] {
                let error = tx.execute(insert, []).unwrap_err();
                assert!(error.to_string().contains(index), "{error}");
            }
            Ok(())
        })
        .await
        .unwrap();
}

#[tokio::test]
async fn a_non_delivery_receipt_releases_only_the_claim_it_proves() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    seed(dir);
    let ledger = ledger(dir);
    move_in(&store, dir, &ledger).await;
    store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
    let release = |stamp, epoch: &str| Delivery::ProvenUndelivered {
        started_at_ms: stamp,
        worker_epoch: Some(epoch.into()),
        receipt_key: "receipt".into(),
    };
    assert!(step(&store, "first", Delivery::Claim).await);
    assert!(step(&store, "first", Delivery::Epoch("epoch".into())).await);
    assert!(!step(&store, "second", release(10, "epoch")).await);
    assert!(!step(&store, "first", release(9, "epoch")).await);
    assert!(!step(&store, "first", release(10, "old")).await);
    assert!(step(&store, "first", release(10, "epoch")).await);
    store.return_swarm_workers().await.unwrap();
    let view = store.swarm_workers().await.unwrap();
    let n = &view.notices[0];
    assert_eq!(n.last_undelivered_key.as_deref(), Some("receipt"));
    assert!(
        n.dispatch_started_at_ms.is_none()
            && n.dispatch_command_id.is_none()
            && n.dispatch_worker_epoch.is_none()
    );
    move_in(&store, dir, &ledger).await;
    assert!(step(&store, "second", Delivery::Claim).await);
    assert!(step(&store, "second", Delivery::Epoch("epoch".into())).await);
    assert!(!step(&store, "second", release(10, "epoch")).await);
    assert!(step(&store, "second", Delivery::Accepted(8)).await);
    assert!(
        !step(
            &store,
            "second",
            Delivery::ProvenUndelivered {
                started_at_ms: 10,
                worker_epoch: Some("epoch".into()),
                receipt_key: "other".into()
            }
        )
        .await
    );
}

#[tokio::test]
async fn late_echo_for_a_commandless_main_notice_matches_the_completion() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    let db = seed(dir);
    db.execute("INSERT INTO subagent_notices
        (completion_id,subagent_id,turn_seq,parent_session_id,clear_generation,state,reason,notice_text,created_at_ms,updated_at_ms)
        VALUES(?,'w',1,'parent',0,'unknown','dispatch_unconfirmed','finished',5,5)",
        [completion_id_for_subagent_turn("w",1)]).unwrap();
    move_in(&store, dir, &ledger(dir)).await;
    assert!(!step(&store, "retry", Delivery::Claim).await);
    assert!(
        !store
            .swarm_worker_notice(
                "parent".into(),
                0,
                completion_id_for_subagent_turn("w", 2),
                String::new(),
                Delivery::Accepted(9),
                12
            )
            .await
            .unwrap()
    );
    assert!(step(&store, "", Delivery::Accepted(9)).await);
    assert!(step(&store, "", Delivery::Consumed).await);
    store.return_swarm_workers().await.unwrap();
    let view = store.swarm_workers().await.unwrap();
    assert_eq!(view.notices[0].echo_seq, Some(9));
    assert_eq!(view.notices[0].state, NoticeDeliveryState::Consumed);
}

#[tokio::test]
async fn restore_holds_unconfirmed_workers_and_keeps_later_cancellation_and_kill() {
    use crate::store::{ledger_place::Settle, subagents::SubagentCleanupState};
    let dir = tempfile::tempdir().unwrap();
    let store = start(dir.path()).await;
    seed(dir.path());
    let earlier = store.swarm_workers().await.unwrap();
    let mut later = earlier.clone();
    let turn = &mut later.turns[0];
    turn.cancel_requested_at_ms = Some(5);
    turn.cancel_operation_id = Some("cancel".into());
    turn.cancel_state = Some("accepted".into());
    let held = Workers::join(earlier.clone(), Some(&later), &parents()).unwrap();
    assert_eq!(held.sessions[0].state, SubagentState::Stopping);
    assert_eq!(held.turns[0].state, SubagentTurnState::Failed);
    assert_eq!(held.turns[0].cancel_operation_id.as_deref(), Some("cancel"));
    assert_eq!(held.turns[0].cancel_state.as_deref(), Some("settled"));
    assert_eq!(held.capacity("runtime").total, 1);
    assert_eq!(held.for_revocation("account").len(), 1);
    later.sessions[0].state = SubagentState::Killed;
    later.sessions[0].cleanup_state = SubagentCleanupState::Confirmed;
    later.sessions[0].killed_at_ms = Some(6);
    later.turns[0].state = SubagentTurnState::Stopped;
    later.turns[0].finished_at_ms = Some(6);
    // A kill can settle both histories only when neither has a live hold.
    let mut earlier = earlier;
    earlier.sessions[0].state = SubagentState::Failed;
    earlier.sessions[0].cleanup_state = SubagentCleanupState::Confirmed;
    earlier.turns[0].state = SubagentTurnState::Failed;
    for (chosen, other) in [(&earlier, &later), (&later, &earlier)] {
        let joined = Workers::join(chosen.clone(), Some(other), &parents()).unwrap();
        assert_eq!(joined.sessions[0].state, SubagentState::Killed);
        assert_eq!(joined.sessions[0].killed_at_ms, Some(6));
        assert_eq!(joined.turns[0].state, SubagentTurnState::Stopped);
        assert_eq!(joined.turns[0].cancel_state.as_deref(), Some("settled"));
        assert_eq!(joined.capacity("runtime").total, 0);
        assert!(joined.for_revocation("account").is_empty());
    }
}

#[tokio::test]
async fn choosing_either_store_keeps_workers_missing_from_the_selected_copy() {
    use crate::store::{Keep, subagents::SubagentCleanupState};
    for (keep, missing_parent) in [
        (Keep::Main, false),
        (Keep::Main, true),
        (Keep::Home, false),
        (Keep::Home, true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = start(dir).await;
        let db = Connection::open(dir.join("main")).unwrap();
        db.execute("VACUUM INTO ?", [dir.join("copy").to_str().unwrap()])
            .unwrap();
        let copy = Connection::open(dir.join("copy")).unwrap();
        if keep == Keep::Main || missing_parent {
            db.execute_batch(SEED).unwrap();
        } else {
            copy.execute_batch(SEED).unwrap();
        }
        if missing_parent {
            copy.execute("DELETE FROM sessions WHERE id='parent'", [])
                .unwrap();
        }
        let ledger = ledger(dir);
        move_in(&store, dir, &ledger).await;
        drop((store, copy, db));
        let restored = open(dir, "copy").await;
        assert!(
            restored
                .locate_swarm_workers(Some(dir.join("home")))
                .await
                .is_err()
        );
        assert!(restored.connect_swarm_workers(&ledger).await.is_err());
        let shown = restored.swarm_workers_doubt().await.unwrap().unwrap();
        let side = if keep == Keep::Main { "main" } else { "home" };
        assert_eq!(shown[side]["loses"][0]["possibly_running"][0][0], "w");
        restored
            .settle_swarm_workers(keep, shown["accept"].as_str().unwrap())
            .await
            .unwrap();
        let view = restored.swarm_workers().await.unwrap();
        assert_eq!(view.capacity("runtime").total, 1);
        let workers = view.for_revocation("account");
        assert_eq!(workers.len(), 1);
        assert_eq!(workers[0].state, SubagentState::Stopping);
        assert_eq!(workers[0].cleanup_state, SubagentCleanupState::Unconfirmed);
        if missing_parent {
            assert_eq!(view.detached.len(), 1);
            assert!(view.turns.is_empty());
            assert!(
                view.recovered_text("owner", "parent")
                    .any(|r| r.text == "prompt")
            );
        } else {
            assert_eq!(view.turn("w", 1).unwrap().state, SubagentTurnState::Failed);
        }
        if keep == Keep::Main {
            move_in(&restored, dir, &ledger).await;
        }
        restored.return_swarm_workers().await.unwrap();
        assert_eq!(restored.swarm_workers().await.unwrap(), view);
    }
}

#[tokio::test]
async fn a_later_turn_or_unconfirmed_cleanup_overrides_an_old_kill_or_idle() {
    use crate::store::{ledger_place::Settle, subagents::SubagentCleanupState as Cleanup};
    let dir = tempfile::tempdir().unwrap();
    let store = start(dir.path()).await;
    seed(dir.path());
    let mut old = store.swarm_workers().await.unwrap();
    old.turns[0].state = SubagentTurnState::Stopped;
    let mut later = old.clone();
    later.sessions[0].active_turn_seq = 2;
    later.sessions[0].turn_count = 2;
    let mut next = later.turns[0].clone();
    next.turn_seq = 2;
    next.operation_id = "next".into();
    next.state = SubagentTurnState::Running;
    later.turns.push(next);
    for state in [SubagentState::Idle, SubagentState::Killed] {
        old.sessions[0].state = state;
        old.sessions[0].cleanup_state = Cleanup::Confirmed;
        for live in [SubagentState::Running, SubagentState::Killed] {
            later.sessions[0].state = live;
            later.sessions[0].cleanup_state = Cleanup::Unconfirmed;
            for (chosen, other) in [(&old, &later), (&later, &old)] {
                let joined = Workers::join(chosen.clone(), Some(other), &parents()).unwrap();
                let worker = joined.session("w").unwrap();
                assert_eq!(worker.state, SubagentState::Stopping);
                assert_eq!(worker.cleanup_state, Cleanup::Unconfirmed);
                assert_eq!((worker.active_turn_seq, worker.turn_count), (2, 2));
                assert_eq!(
                    joined.turn("w", 2).unwrap().state,
                    SubagentTurnState::Failed
                );
                assert_eq!(joined.capacity("runtime").total, 1);
                assert_eq!(joined.for_revocation("account").len(), 1);
            }
        }
    }
}

#[tokio::test]
async fn one_open_cleanup_does_not_roll_back_another_parents_purge() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let store = start(dir).await;
    let db = seed(dir);
    store.insert_session(&session("second")).await.unwrap();
    db.execute_batch(
        "INSERT INTO subagent_sessions
        (subagent_id,parent_session_id,child_session_id,operation_id,args_hash,owner_user_id,
        provider_account_id,runtime_machine_id,target_machine_id,type_name,role,workspace_mode,
        state,cleanup_state,created_at_ms,updated_at_ms)
        VALUES('done','second','finished','op','hash','owner','account','runtime','target','worker',
        'review','share','killed','confirmed',1,1)",
    )
    .unwrap();
    // The stale session_work view in Main permits the purge. Only Home
    // knows the worker may still run and has its unacknowledged result.
    db.execute_batch(
        "UPDATE subagent_sessions SET state='killed',cleanup_state='confirmed';
                      UPDATE subagent_turns SET state='stopped';",
    )
    .unwrap();
    db.execute("INSERT INTO subagent_notices
        (completion_id,subagent_id,turn_seq,parent_session_id,clear_generation,state,notice_text,created_at_ms,updated_at_ms)
        VALUES(?,'w',1,'parent',0,'consumed','finished',5,5)",[completion_id_for_subagent_turn("w",1)]).unwrap();
    let history = serde_json::json!({
        "owner_user_id":"owner","parent_session_id":"parent","worker":"w","turn":1,
        "operation":"op","field":"report","text":"displaced report",
    })
    .to_string();
    db.execute(
        "INSERT INTO swarm_worker_history VALUES(?,?)",
        [crate::digest::hex_sha256(history.as_bytes()), history],
    )
    .unwrap();
    let ledger = ledger(dir);
    ledger
        .install_core::<crate::session_rows::SessionTables>()
        .unwrap();
    for id in ["parent", "second"] {
        store.delete_session(id).await.unwrap();
    }
    move_in(&store, dir, &ledger).await;
    let place = store.worker_place().await.unwrap();
    place
        .home()
        .unwrap()
        .write::<Workers, _>(|tx| {
            tx.execute(
                "UPDATE core_swarm_workers_sessions SET entry=json_set(entry,
                    '$.state','stopping','$.cleanup_state','unconfirmed') WHERE id='w'",
                [],
            )?;
            Ok(())
        })
        .await
        .unwrap();
    drop(place);
    assert_eq!(
        store
            .swarm_workers()
            .await
            .unwrap()
            .capacity("runtime")
            .total,
        1
    );
    assert_eq!(store.swarm_workers().await.unwrap().history.len(), 1);
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 2);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 2);
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    let view = store.swarm_workers().await.unwrap();
    assert!(view.sessions.is_empty() && view.turns.is_empty() && view.notices.is_empty());
    assert!(view.history.is_empty());
    let old: i64 = db
        .query_row("SELECT count(*) FROM swarm_worker_history", [], |row| {
            row.get(0)
        })
        .unwrap();
    assert_eq!(old, 0);
    assert_eq!(view.detached.len(), 1);
    store.return_swarm_workers().await.unwrap();
    let main = store.swarm_workers().await.unwrap();
    assert_eq!(main, view);
    assert_eq!(main.for_revocation("account")[0].subagent_id, "w");
    assert_eq!(main.capacity("runtime").total, 1);
    move_in(&store, dir, &ledger).await;
    assert_eq!(store.swarm_workers().await.unwrap(), main);
}

#[tokio::test]
async fn displaced_worker_results_are_read_only_for_either_restore_choice() {
    use crate::store::{Keep, ledger_place::Settle};
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let store = start(dir).await;
        let db = seed(dir);
        db.execute_batch(
            "UPDATE subagent_sessions SET last_report='old summary';
            UPDATE subagent_turns SET report='old result';",
        )
        .unwrap();
        db.execute("VACUUM INTO ?", [dir.join("older").to_str().unwrap()])
            .unwrap();
        let ledger = ledger(dir);
        move_in(&store, dir, &ledger).await;
        store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
        drop((store, db));

        let restored = open(dir, "older").await;
        assert!(
            restored
                .locate_swarm_workers(Some(dir.join("home")))
                .await
                .is_err()
        );
        assert!(restored.connect_swarm_workers(&ledger).await.is_err());
        let shown = restored.swarm_workers_doubt().await.unwrap().unwrap();
        let token = shown["accept"].as_str().unwrap();
        restored.settle_swarm_workers(keep, token).await.unwrap();
        let view = restored.swarm_workers().await.unwrap();
        let saved = |field: &str, text: &str| {
            view.recovered_text("owner", "parent")
                .any(|r| r.worker == "w" && r.field == field && r.text == text)
        };
        match keep {
            Keep::Main => {
                assert!(saved("report", "done"));
                assert!(saved("last_report", "done"));
                assert!(saved("notice_text", "finished"));
                assert!(view.notices.is_empty());
                move_in(&restored, dir, &ledger).await;
            }
            Keep::Home => {
                assert!(saved("last_report", "old summary"));
                assert!(saved("report", "old result"));
                assert_eq!(view.notices[0].state, NoticeDeliveryState::Unknown);
            }
        }
        assert_eq!(view.recovered_text("other", "parent").count(), 0);
        assert_eq!(view.recovered_text("owner", "other").count(), 0);
        assert!(
            !Workers::copy(&view)
                .unwrap()
                .to_string()
                .contains("old result")
        );
        assert!(!step(&restored, "retry", Delivery::Claim).await);
        assert_eq!(restored.swarm_workers().await.unwrap(), view);
        restored.return_swarm_workers().await.unwrap();
        assert_eq!(restored.swarm_workers().await.unwrap(), view);
        move_in(&restored, dir, &ledger).await;
        assert_eq!(restored.swarm_workers().await.unwrap(), view);
    }
}

#[tokio::test]
async fn conflicting_turns_and_parentless_text_survive_repeated_choices() {
    use crate::store::ledger_place::Settle;
    let dir = tempfile::tempdir().unwrap();
    let store = start(dir.path()).await;
    seed(dir.path());
    move_in(&store, dir.path(), &ledger(dir.path())).await;
    store.settle_swarm_worker(settle(0)).await.unwrap().unwrap();
    let original = store.swarm_workers().await.unwrap();
    for same_sequence in [true, false] {
        let mut changed = original.clone();
        changed.sessions[0].last_report = Some("different summary".into());
        let t = &mut changed.turns[0];
        if same_sequence {
            t.operation_id = "other".into();
        } else {
            t.turn_seq = 2;
            changed.notices.clear();
        }
        t.report = Some("different result".into());
        for (kept, other) in [(&original, &changed), (&changed, &original)] {
            let joined = Workers::join(kept.clone(), Some(other), &parents()).unwrap();
            let report = other.turns[0].report.as_deref().unwrap();
            assert!(
                joined
                    .recovered_text("owner", "parent")
                    .any(|r| r.field == "report" && r.text == report)
            );
            let detached =
                Workers::join(joined, Some(other), &std::collections::BTreeSet::default()).unwrap();
            assert!(detached.turns.is_empty() && detached.notices.is_empty());
            let history = detached
                .recovered_text("owner", "parent")
                .map(|r| r.text.as_str())
                .collect::<Vec<_>>();
            for text in ["done", "different summary", "different result", "finished"] {
                assert!(history.contains(&text), "{text}");
            }
            let again = Workers::join(
                detached.clone(),
                Some(other),
                &std::collections::BTreeSet::default(),
            )
            .unwrap();
            assert_eq!(again.history, detached.history);
        }
    }
}
