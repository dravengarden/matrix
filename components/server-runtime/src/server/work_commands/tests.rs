//! Read, Clear and purge of a session whose work has moved, through the Home that a
//! server opens, compared with a main Store that never moved.
use std::path::Path;

use serde_json::json;

use super::*;
use crate::{
    actor_ledger::WriteClass,
    ledger_format,
    managed_calls::lifecycle::State,
    server::{
        home_admission_http::startup::OpenedHomeAdmission,
        principal::tests::{open, state, store as open_store},
    },
    store::{
        Store,
        background_commands::{
            AdmitBackgroundCommand, BackgroundCleanupState as Cleanup,
            BackgroundCommandState as Ended, SettleBackgroundCommand,
        },
        completion_id_for_call,
        fixtures::{managed_call, managed_call_in, session, workflow},
        notices::ledger::NoticeTables,
    },
};

mod new_work;
mod startup;

const SESSIONS: [&str; 2] = ["a", "b"];
/// Long before the Clear, which takes the time of the clock.
const LONG_AGO: i64 = 10;

async fn call(store: &Store, parent: &str, n: usize, steps: &[State]) {
    let (id, child) = (format!("{parent}-c{n}"), format!("{parent}-k{n}"));
    let ids = [parent, id.as_str(), child.as_str(), id.as_str()];
    let (mut now, request) = managed_call(ids, "look", n != 1, LONG_AGO);
    store.admit_managed_call(&now, &request).await.unwrap();
    for step in steps {
        let next = managed_call_in(&now, *step, LONG_AGO + 1);
        assert!(store.advance_managed_call(&now, &next).await.unwrap());
        now = next;
    }
}

async fn command(store: &Store, session: &str, n: usize) {
    let id = format!("{session}-bg{n}");
    let new = AdmitBackgroundCommand {
        command_id: id.clone(),
        session_id: session.into(),
        owner_user_id: "owner".into(),
        provider_account_id: String::new(),
        target_machine_id: "host-a".into(),
        operation_id: id.clone(),
        args_hash: "h".into(),
        expected_clear_generation: None,
        command_preview: "run".into(),
        cwd: "/tmp".into(),
        deadline_ms: 100,
        now_ms: LONG_AGO,
    };
    store.admit_background_command(new).await.unwrap();
    if n == 0 {
        return;
    }
    let end = SettleBackgroundCommand {
        command_id: id,
        state: Ended::Completed,
        cleanup_state: Cleanup::Confirmed,
        exit_code: Some(0),
        reason: None,
        output_preview: None,
        output_total_bytes: 0,
        output_truncated: false,
        finished_at_ms: 20,
        now_ms: 20,
        enqueue_notice: true,
        notice_text: Some("done".into()),
    };
    store.settle_background_command(end).await.unwrap();
}

/// Each session has work that is open, over, told, and read.
async fn main_store(dir: &Path) -> Store {
    let store = open_store(dir).await;
    let ended = [State::Starting, State::Running, State::Completed];
    for id in SESSIONS {
        store.insert_session(&session(id)).await.unwrap();
        // Nobody hears of the second one.
        for (n, steps) in [&ended[..], &ended, &ended[..2], &ended].iter().enumerate() {
            call(&store, id, n, steps).await;
        }
        for n in 0..3 {
            command(&store, id, n).await;
        }
        let run = workflow(&format!("{id}-w"), id, LONG_AGO);
        store.admit_workflow(run).await.unwrap();
    }
    // The third command was heard of, and the turn that heard it runs.
    let heard = "UPDATE background_command_notices SET state='accepted',echo_seq=7,
             dispatch_started_at_ms=5 WHERE command_id LIKE '%-bg2'";
    store.execute_for_test(heard).await.unwrap();
    store
}

/// What a person and the recovery see of the session.
async fn seen(store: &Store, session: &str) -> Vec<String> {
    let mut all = Vec::new();
    for n in 0..4 {
        let id = format!("{session}-c{n}");
        let notice = store.call_notice_delivery(session, &id).await.unwrap();
        all.push(format!(
            "{id} {:?} {} {:?}",
            store
                .managed_call(session, &id)
                .await
                .unwrap()
                .map(|c| c.state),
            store.managed_call_dismissed(session, &id).await.unwrap(),
            notice.map(|notice| (notice.state, notice.reason)),
        ));
    }
    for n in 0..3 {
        let id = format!("{session}-bg{n}");
        let command = store.background_command_by_id(&id).await.unwrap();
        let notice = format!("bg-command-notice:{id}");
        let notice = store
            .background_command_notice(session, &notice)
            .await
            .unwrap();
        all.push(format!(
            "{id} {:?} {:?}",
            command.map(|command| command.state),
            notice.map(|notice| (notice.state, notice.reason)),
        ));
    }
    let run = store
        .get_workflow_by_id(&format!("{session}-w"))
        .await
        .unwrap();
    all.push(format!(
        "{:?}",
        run.map(|run| (run.state, run.clear_generation, run.handoff_state))
    ));
    all
}

struct Moved {
    store: Store,
    home: OpenedHomeAdmission,
    stop: tokio::sync::watch::Sender<bool>,
}

/// In the order of a start. Nothing is connected yet.
async fn start(dir: &Path) -> Moved {
    let store = open_store(dir).await;
    let floor = dir.join("floor.json");
    let home = state(dir);
    store
        .locate_notices(Some(&home), Some(&floor))
        .await
        .unwrap();
    let home = open(dir).await;
    let (stop, _) = tokio::sync::watch::channel(false);
    Moved { store, home, stop }
}

impl Moved {
    async fn move_all(&self, dir: &Path) {
        let floor = dir.join("floor.json");
        let text = json!({"schema": 1, "readerSchema": ledger_format::WORK});
        std::fs::write(&floor, text.to_string()).unwrap();
        let ledger = self.home.service.ledger().await.unwrap();
        let hold = self.store.hold_notices().unwrap();
        self.store
            .move_with_open_for_test(&hold, &state(dir), &ledger, &floor)
            .await
            .unwrap();
    }

    async fn connect(&self) {
        self.connect_to(Sessions(Arc::default())).await;
    }

    async fn connect_to(&self, desk: impl Desk + Send + Sync + 'static) {
        let ledger = self.home.service.ledger().await.unwrap();
        let commands = commands(&self.home.service, desk);
        self.store.connect_work(&ledger, commands).await.unwrap();
        let effects = crate::actor_runtime::EffectHandlers::default();
        self.home
            .service
            .start_actors(effects, self.stop.subscribe())
            .await;
    }

    async fn stop(self) {
        let _ = self.stop.send(true);
        let runtime = Arc::downgrade(&self.home.runtime().unwrap());
        drop(self);
        gone(&runtime).await;
    }

    /// Wait until the session looks like this.
    async fn becomes(&self, session: &str, expected: &[String]) {
        for _ in 0..400 {
            if seen(&self.store, session).await == expected {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(10)).await;
        }
        assert_eq!(seen(&self.store, session).await, expected);
    }

    async fn rows_of(&self, session: &str) -> i64 {
        let ledger = self.home.service.ledger().await.unwrap();
        let of = format!("{session}-%");
        ledger
            .read(|db| {
                let sql = "SELECT (SELECT count(*) FROM core_calls_records WHERE call LIKE ?1)
                    + (SELECT count(*) FROM core_tasks_commands WHERE command LIKE ?1)
                    + (SELECT count(*) FROM core_workflows_runs WHERE workflow LIKE ?1)
                    + (SELECT count(*) FROM core_notices_rows WHERE notice LIKE '%:'||?1)";
                Ok(db.query_row(sql, [of], |row| row.get(0))?)
            })
            .unwrap()
    }
}

/// The next start needs the ledger for itself.
async fn gone<T>(runtime: &std::sync::Weak<T>) {
    for _ in 0..4_000 {
        if runtime.strong_count() == 0 {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(5)).await;
    }
    panic!("something still uses the Home");
}

/// The thread that writes to the ledger gives up the Home some time after its last
/// user. A new process may only open it then.
fn released(dir: &Path) {
    let Ok(home) = std::fs::File::open(state(dir)) else {
        return;
    };
    for _ in 0..4_000 {
        if home.try_lock().is_ok() {
            return;
        }
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    panic!("something still holds the Home");
}

async fn clear(store: &Store, session: &str) {
    let now = chrono::Utc::now().timestamp_millis();
    store
        .clear_conversation(session, now, None, None, None)
        .await
        .unwrap();
}

async fn read(store: &Store, session: &str, n: usize) {
    let id = format!("{session}-c{n}");
    let notice = completion_id_for_call(&id);
    store
        .mark_call_notice_consumed_for_result_read(session, &id, &notice, 50)
        .await
        .unwrap();
}

/// Both sessions are read and cleared, one with the Home open, and one while it is
/// not: the next start finishes that Clear.
#[tokio::test]
async fn read_clear_and_purge_do_what_they_do_today() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let main = main_store(old.path()).await;
    drop(main_store(new.path()).await);
    let moved = start(new.path()).await;
    moved.move_all(new.path()).await;
    // No session is here to give a notice back, so each has done that already.
    let ledger = moved.home.service.ledger().await.unwrap();
    let given_back = ledger.core::<NoticeTables, _>(WriteClass::Control, |tx| {
        let held = "UPDATE core_notices_rows SET moving='\"held\"' WHERE state='enqueued'";
        Ok(tx.execute(held, [])?)
    });
    assert_ne!(given_back.await.unwrap(), 0);
    drop(ledger);
    moved.connect().await;
    for id in SESSIONS {
        assert_eq!(seen(&moved.store, id).await, seen(&main, id).await);
    }

    for (store, session) in [(&main, "a"), (&moved.store, "a")] {
        read(store, session, 0).await;
        read(store, session, 0).await;
    }
    moved.becomes("a", &seen(&main, "a").await).await;
    clear(&main, "a").await;
    clear(&moved.store, "a").await;
    let cleared = seen(&main, "a").await;
    assert!(cleared[0].contains("true") && cleared[4].contains("Stopping"));
    moved.becomes("a", &cleared).await;
    // Again changes nothing.
    moved.store.settle_moved_work().await.unwrap();
    moved.becomes("a", &cleared).await;
    moved.stop().await;

    // This one is cleared while no Home is open, as after a crash.
    let moved = start(new.path()).await;
    let before = seen(&moved.store, "b").await;
    clear(&main, "b").await;
    clear(&moved.store, "b").await;
    moved.store.finish_work_clears(None).await.unwrap_err();
    assert_eq!(seen(&moved.store, "b").await, before);
    moved.stop().await;
    let moved = start(new.path()).await;
    moved.connect().await;
    let cleared = seen(&main, "b").await;
    assert_ne!(cleared, before);
    moved.becomes("b", &cleared).await;
    moved.becomes("a", &seen(&main, "a").await).await;

    // Their open work keeps both from being purged.
    for store in [&main, &moved.store] {
        for id in SESSIONS {
            store.delete_session(id).await.unwrap();
        }
        assert_eq!(store.purge_deleted(-1).await.unwrap(), 0);
    }
    let ledger = moved.home.service.ledger().await.unwrap();
    ledger
        .core::<call_rows::CallTables, _>(WriteClass::Control, |tx| {
            // As if all of it had ended.
            tx.execute(
                "UPDATE core_calls_records SET active=0 WHERE parent='b'",
                [],
            )?;
            tx.execute(
                "UPDATE core_tasks_commands SET active=0, held=0 WHERE session='b'",
                [],
            )?;
            tx.execute("UPDATE core_workflows_runs SET held=0 WHERE parent='b'", [])?;
            Ok(())
        })
        .await
        .unwrap();
    assert_eq!(moved.store.purge_deleted(-1).await.unwrap(), 1);
    assert!(
        moved.rows_of("b").await > 0,
        "a crash right after the purge"
    );
    let kept = moved.rows_of("a").await;
    // An older main Store does not know the session either, and proves nothing.
    let forget = "DELETE FROM session_purges";
    moved.store.execute_for_test(forget).await.unwrap();
    let there = moved.rows_of("b").await;
    moved.store.settle_moved_work().await.unwrap();
    assert_eq!(moved.rows_of("b").await, there);
    let proof = "INSERT INTO session_purges(session_id,purged_at_ms) VALUES ('b',1)";
    moved.store.execute_for_test(proof).await.unwrap();
    for _ in 0..2 {
        moved.store.settle_moved_work().await.unwrap();
        assert_eq!(moved.rows_of("b").await, 0);
        assert_eq!(moved.rows_of("a").await, kept);
    }
    moved.stop().await;
}
