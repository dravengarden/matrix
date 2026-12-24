//! The same start, with the watches of the last Controller in the main Store and in
//! the ledger. The session that waits is one of Claude Code, and only a fake.
use std::{path::Path, sync::atomic::AtomicUsize};

use super::super::{
    handoff,
    recovery::{RecoveryJob, finish_live, recover_one},
    tests as fixtures,
};
use super::*;
use crate::{
    actor_runtime::tests::{
        Host,
        notices::{Decides, calls::calls_home, session, settle as arrive},
    },
    ledger_format,
    server::capability_exposure::test_support::OWNER_ID,
    store::{NoticeDeliveryState, notices::ledger as rows},
};

const WAITS: [&str; 2] = ["planner", "next"];

async fn open_home(store: &Store, dir: &Path) -> Arc<Host> {
    move_into(store, dir, calls_home(dir).await.unwrap()).await
}

/// Give the notices of `store`, and all that writes them, to the actors of `host`.
pub(in crate::server) async fn move_into(store: &Store, dir: &Path, host: Host) -> Arc<Host> {
    let host = Arc::new(host);
    let floor = dir.join("floor.json");
    let text = json!({"schema": 1, "readerSchema": ledger_format::WORKFLOWS});
    std::fs::write(&floor, text.to_string()).unwrap();
    let commands = Decides(Arc::clone(&host), AtomicUsize::new(0));
    let commands = Arc::new(commands);
    store
        .connect_notices(host.ledger(), commands)
        .await
        .unwrap();
    store.connect_notice_rows(host.ledger()).await.unwrap();
    let hold = store.hold_notices().unwrap();
    store
        .move_notices_for_test(&hold, dir, host.ledger(), &floor)
        .await
        .unwrap();
    assert!(store.watches_have_moved().await.unwrap());
    host
}

/// What waits for the sessions, or was given to them.
async fn told(state: &AppState, host: Option<&Arc<Host>>) -> Vec<(String, String)> {
    let mut all = Vec::new();
    if let Some(host) = host {
        arrive(host).await.unwrap();
    }
    for id in WAITS {
        let queue = state.hub.durable_pending_snapshot(id).unwrap().0;
        let queued = queue.into_iter().map(|row| row.text);
        let texts: Vec<_> = match host {
            Some(host) => {
                assert_eq!(queued.count(), 0, "the Hub gets nothing any more");
                let told = session(host, &format!("session:{id}")).told;
                told.into_iter().map(|(_, text)| text).collect()
            }
            None => queued.collect(),
        };
        all.extend(texts.into_iter().map(|text| (id.to_owned(), text)));
    }
    all.sort();
    all
}

fn old_watch(target: &str, age: Duration) -> Watch {
    let owner = Some(OWNER_ID.to_owned());
    let mut watch = Watch::new(
        "planner".into(),
        owner,
        target.into(),
        "brief".into(),
        false,
    );
    watch.record.generation = "last".into();
    watch.record.started_at_ms -= i64::try_from(age.as_millis()).unwrap();
    watch
}

fn registration(state: &Arc<AppState>, watch: &Watch) -> registry::Registration {
    registry::Registration::new(Arc::clone(state), reserve().unwrap().unwrap(), watch)
}

async fn found(store: &Store, target: &str) -> Option<PeerWatch> {
    let all = store.peer_watches_before_generation(&GENERATION).await;
    all.unwrap().into_iter().find(|one| one.target == target)
}

/// Everything that the sessions hear, step by step.
async fn play(moves: bool) -> Vec<Vec<(String, String)>> {
    let mut fixture = fixtures::fixture().await;
    let (stop, writer) = fixtures::attach_store_hub(&mut fixture);
    fixture.add("planner", "claude-code", false).await;
    fixture.add("next", "claude-code", false).await;
    fixtures::store_long_turn(&fixture, "done", true).await;
    fixtures::store_long_turn(&fixture, "runs", false).await;
    for target in ["old", "other", "idle"] {
        fixture.add(target, "codex", false).await;
    }
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap();
    let days = Duration::from_secs(2 * 24 * 60 * 60);
    let mut gone = state.hub.session_list().remove(0);
    gone.id = "gone".into();
    store.insert_session(&gone).await.unwrap();
    for (target, age) in [
        ("done", Duration::ZERO),
        ("runs", Duration::ZERO),
        ("gone", Duration::ZERO),
        ("old", days),
        ("other", Duration::ZERO),
        ("idle", Duration::ZERO),
    ] {
        let watch = old_watch(target, age).record;
        store.insert_peer_watch(&watch).await.unwrap();
    }
    store.delete_session("gone").await.unwrap();
    // This one was for another session with the same ID.
    let other = "UPDATE peer_watches SET target_created_at_ms=5 WHERE target='other'";
    store.execute_for_test(other).await.unwrap();

    let dir = tempfile::tempdir().unwrap();
    let host = match moves {
        true => Some(open_home(store, dir.path()).await),
        false => None,
    };
    let mut steps = vec![told(state, host.as_ref()).await];

    // The recovery of a start, twice: a crash in between repeats it.
    let age = crate::server::startup_tasks::RUNTIME_RECONCILIATION_MACHINE_ABSENCE_LIMIT;
    for _ in 0..2 {
        store.resume_moved_watches().await.unwrap();
        for target in ["done", "gone", "old", "other"] {
            if let Some(record) = found(store, target).await {
                let job = recover_one(state, store, RecoveryJob::new(record), age).await;
                assert!(job.is_none(), "{target}");
            }
            assert_eq!(found(store, target).await, None, "{target}");
        }
        steps.push(told(state, host.as_ref()).await);
    }

    // A turn that still ran is watched again, and its end is told.
    let running = found(store, "runs").await.unwrap();
    let job = recover_one(state, store, RecoveryJob::new(running), age).await;
    assert!(job.is_none());
    assert!(state.peer_watches.has_open_watch_for_target("runs"));
    state.hub.set_status("runs", Status::Crashed, None);
    for _ in 0..1_000 {
        if found(store, "runs").await.is_none() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
    }
    assert_eq!(found(store, "runs").await, None);
    steps.push(told(state, host.as_ref()).await);

    // A target without activity is reported, and that is taken back.
    let mut watch = old_watch("idle", Duration::ZERO);
    watch.record = found(store, "idle").await.unwrap();
    let mut reminders = Reminders {
        sent: 1,
        idle_sent: true,
        ..Reminders::default()
    };
    let mut saved = Vec::new();
    let sent = send_idle_advisory(state, &watch, &mut reminders, &mut saved, Vec::new());
    assert_eq!(sent.await, Ok(Some(Reminder::Idle)));
    steps.push(told(state, host.as_ref()).await);
    assert!(
        found(store, "idle")
            .await
            .unwrap()
            .reminders
            .contains(":r1")
    );
    let hub = &state.hub;
    reminders.withdraw_all(hub, Some(store), "planner").await;
    if let Some(host) = &host {
        arrive(host).await.unwrap();
        let read = |db: &_| rows::one(db, "planner", "session-notice:idle:brief:r1");
        let notice = host.ledger().read(read).unwrap().unwrap().notice;
        assert_ne!(notice.state, NoticeDeliveryState::Enqueued);
    } else {
        let rest = told(state, None).await;
        assert!(!rest.iter().any(|(_, text)| text.contains("Reminder")));
    }

    // Another session takes over, and only that one hears the end.
    let registration = registration(state, &watch);
    let record = &mut watch.record;
    assert!(handoff::moves_for_test(state, &registration, record, "next").await);
    if let Some(host) = &host {
        arrive(host).await.unwrap();
    }
    let now = found(store, "idle").await.unwrap();
    assert_eq!(now.sender, "next");
    assert!(now.sender_created_at_ms.is_some());
    assert_eq!(now.sender_created_at_ms, record.sender_created_at_ms);
    let end = || Settlement {
        terminal: Terminal::notice("idle:brief".into(), "it ended".into()),
        deferrable: true,
    };
    for _ in 0..2 {
        finish_live(state, &registration, record, end()).await;
    }
    let mut last = told(state, host.as_ref()).await;
    last.retain(|(_, text)| !text.contains("Reminder"));
    steps.push(last);

    stop.send_replace(true);
    drop(registration);
    drop(fixture);
    writer.await.unwrap();
    steps
}

#[tokio::test(flavor = "multi_thread")]
async fn a_start_tells_the_same_from_the_ledger() {
    let (today, moved) = (play(false).await, play(true).await);
    assert_eq!(moved, today);
    assert_eq!(today[0], []);
    assert_eq!(today[1].len(), 3, "{today:?}");
    assert_eq!(today[2], today[1], "nothing is told twice");
    let last = today.last().unwrap();
    assert_eq!(last[0], ("next".to_owned(), "it ended".to_owned()));
    assert_eq!(last.len(), 5, "{last:?}");
}
