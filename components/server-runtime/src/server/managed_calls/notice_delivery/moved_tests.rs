//! A start whose notices are in the Home ledger: only copies of them are left in the
//! queues of the Hub.
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

use anyhow::Result;
use serde_json::json;

use super::recovery_tests::{own, queue_row, user_chunk};
use super::tests::{TestController, admit_and_complete_call, insert_parent, setup_store};
use super::*;
use crate::{
    actor_runtime::tests::{
        Host,
        notices::{Decides, calls::calls_beside, session, settle},
    },
    core::Event,
    ledger_format,
    prompt_origin::DeliveryOrigin,
    server::startup_tasks::reconcile_runtimes,
    store::notices::{ledger as rows, start::NoticeHold},
};

/// The Home of a start, which gets the notices.
struct Home {
    host: Arc<Host>,
    dir: tempfile::TempDir,
}

impl Home {
    async fn open(store: &Store) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let host = Arc::new(calls_beside(dir.path(), Some(store)).await?);
        store
            .prepare_call_outbox_for_test(dir.path(), host.ledger())
            .await?;
        let text = json!({"schema": 1, "readerSchema": ledger_format::WORK});
        std::fs::write(floor(dir.path()), text.to_string())?;
        let commands = Decides(Arc::clone(&host), AtomicUsize::new(0));
        store
            .connect_notices(host.ledger(), Arc::new(commands))
            .await?;
        Ok(Self { host, dir })
    }

    async fn import(&self, store: &Store, hold: &NoticeHold) -> Result<()> {
        let path = self.dir.path();
        store
            .move_with_open_for_test(hold, path, self.host.ledger(), &floor(path))
            .await
    }

    fn sends_nothing(&self) {
        for table in ["deliveries", "effects"] {
            let sql = format!("SELECT count(*) FROM {table}");
            assert_eq!(self.host.scalar(&sql), 0, "{table}");
        }
    }

    /// `state/reason@echo`, as it is recorded for the main Store.
    fn stored(&self, parent: &str, id: &str) -> String {
        let read = self.host.ledger().read(|db| rows::one(db, parent, id));
        let notice = read.unwrap().unwrap().notice;
        format!(
            "{:?}/{}@{}",
            notice.state,
            notice.reason.as_deref().unwrap_or("-"),
            notice
                .echo_seq
                .map_or_else(|| "-".to_owned(), |seq| seq.to_string()),
        )
    }

    /// What the session was told, in this order.
    fn told(&self, parent: &str) -> Vec<(String, String)> {
        session(&self.host, &format!("session:{parent}")).told
    }
}

fn floor(dir: &Path) -> std::path::PathBuf {
    dir.join("floor.json")
}

/// Nothing goes to an agent through the Hub any more.
fn hub_is_quiet(ctrl: &mut TestController) {
    assert!(ctrl.dispatch_rx.try_recv().is_err());
}

/// The queue of "p" and its drafts: ID, message ID, text.
type Rows = Vec<(String, Option<String>, String)>;

fn rows(rows: &[crate::core::QueuedMessage]) -> Rows {
    let row =
        |row: &crate::core::QueuedMessage| (row.id.clone(), row.cmid.clone(), row.text.clone());
    rows.iter().map(row).collect()
}

fn in_hub(hub: &Hub) -> (Rows, Rows) {
    let (queue, drafts) = hub.queue_and_drafts("p", |_| true).unwrap();
    (rows(&queue), rows(&drafts))
}

/// The copies of moved notices leave the queue, and the messages of the owner around
/// them stay as they are, in the Hub and in the main Store. Nobody is told by that,
/// also after a crash before the recovery.
#[tokio::test]
async fn only_the_copies_of_moved_notices_leave_a_queue() -> Result<()> {
    const COPIES: [&str; 2] = ["call-notice:unsent", "call-notice:lost"];
    for crashes in [false, true] {
        let (store, root) = setup_store("moved-around").await;
        insert_parent(&store, "p", "exited").await;
        for id in ["unsent", "lost"] {
            admit_and_complete_call(&store, "p", id, 1_000).await;
        }
        store
            .begin_call_notice_dispatch("p", COPIES[1], "cmd", 2_000)
            .await?;
        let by_owner = |id| queue_row(id, &DeliveryOrigin::Owner);
        let copy = |id| queue_row(id, &own("managed_call"));
        let queue = [
            by_owner("m1"),
            copy(COPIES[0]),
            by_owner("m2"),
            copy(COPIES[1]),
            by_owner("m3"),
        ];
        let drafts = [by_owner("d1")];
        store.update_pending("p", &queue, &drafts).await?;
        let mine = [&queue[0], &queue[2], &queue[4]].map(Clone::clone);
        let left = (rows(&mine), rows(&drafts));

        let hold = store.hold_notices()?;
        let mut ctrl = TestController::start(&store).await;
        ctrl.hub.set_paused("p", true);
        let home = Home::open(&store).await?;
        home.import(&store, &hold).await?;
        drop(hold);
        if crashes {
            ctrl.stop().await;
            ctrl = TestController::start(&store).await;
            ctrl.hub.set_paused("p", true);
        }
        // Its actor has the notice, so the dispatcher never sends a copy.
        for id in COPIES {
            let gate = before_notice_dispatch_in(&ctrl.hub, Some(&store), "p", Some(id)).await;
            assert_eq!(gate, DispatchGate::DropDuplicate, "{id}");
        }
        for _ in 0..2 {
            assert!(!recover_in(&ctrl.hub, &store).await);
            settle(&home.host).await?;
            hub_is_quiet(&mut ctrl);
            assert_eq!(in_hub(&ctrl.hub), left);
            assert!(home.told("p").is_empty());
            for id in COPIES {
                assert_eq!(home.stored("p", id), "Enqueued/-@-");
            }
        }
        // A copy that shows up later is dropped by the dispatcher, and what is not a
        // copy goes on.
        for id in COPIES {
            let gate = before_notice_dispatch_in(&ctrl.hub, Some(&store), "p", Some(id)).await;
            assert_eq!(gate, DispatchGate::DropDuplicate, "{id}");
        }
        let gate = before_notice_dispatch_in(&ctrl.hub, Some(&store), "p", Some("m1")).await;
        assert_eq!(gate, DispatchGate::Proceed(None));
        ctrl.stop().await;
        let ctrl = TestController::start(&store).await;
        assert_eq!(in_hub(&ctrl.hub), left, "as the main Store has it");
        ctrl.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }
    Ok(())
}

/// The Hub is about to give the row back, so it may not take it away. The recovery
/// comes again, and only then the copy goes.
#[tokio::test]
async fn a_copy_that_is_held_goes_with_a_later_recovery() -> Result<()> {
    let (store, root) = setup_store("moved-held").await;
    insert_parent(&store, "p", "exited").await;
    admit_and_complete_call(&store, "p", "lost", 1_000).await;
    let lost = "call-notice:lost";
    store
        .begin_call_notice_dispatch("p", lost, "cmd", 2_000)
        .await?;
    let copy = [queue_row(lost, &own("managed_call"))];
    store.update_pending("p", &copy, &[]).await?;
    let hold = store.hold_notices()?;
    let mut ctrl = TestController::start(&store).await;
    ctrl.hub.set_paused("p", true);
    let home = Home::open(&store).await?;
    home.import(&store, &hold).await?;
    drop(hold);

    let (_, _, held) = ctrl.hub.begin_cancel_handoff("p", lost).unwrap();
    assert!(recover_in(&ctrl.hub, &store).await, "it has to come again");
    settle(&home.host).await?;
    assert_eq!(in_hub(&ctrl.hub).0, rows(&copy));
    drop(held);
    assert!(!recover_in(&ctrl.hub, &store).await);
    settle(&home.host).await?;
    assert_eq!(in_hub(&ctrl.hub).0, rows(&[]));
    hub_is_quiet(&mut ctrl);
    assert!(home.told("p").is_empty());
    assert_eq!(home.stored("p", lost), "Enqueued/-@-");
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// How long the workers have to come back.
const GRACE: Duration = Duration::from_millis(50);

/// A session that was working when the last Controller ended, on this host, with a
/// notice that arrived, one that was handed out and one that was not sent.
async fn working(store: &Store) {
    let machine = "INSERT INTO machines(id, display_name, connection_mode, platform, architecture) \
        VALUES ('local', 'Local', 'local', 'linux', 'x86_64') ON CONFLICT DO NOTHING";
    store.execute_for_test(machine).await.unwrap();
    let meta = json!({
        "id": "p", "provider": "codex", "machine_id": "local", "workspace_id": "project",
        "cwd": "/workspace", "title": "Parent", "origin": "api", "status": "busy",
        "agent_session_id": "native-thread-1"
    });
    store
        .insert_session(&serde_json::from_value(meta).unwrap())
        .await
        .unwrap();
    for (id, at) in [("arrived", 1), ("lost", 2), ("unsent", 3)] {
        admit_and_complete_call(store, "p", id, at).await;
    }
    for id in ["arrived", "lost"] {
        let notice = format!("call-notice:{id}");
        store
            .begin_call_notice_dispatch("p", &notice, "cmd", 1_000)
            .await
            .unwrap();
    }
    let echo = user_chunk("p", 7, "call-notice:arrived");
    store
        .upsert_event_batch(&[echo], &std::collections::HashMap::from([("p".into(), 8)]))
        .await
        .unwrap();
}

fn judge(ctrl: &TestController, store: &Store) -> tokio::task::JoinHandle<()> {
    let control = Arc::new(crate::machine_control::MachineControl::new(
        crate::service_identity::ServiceIdentity::fixture(),
    ));
    let router = crate::runtime_router::RuntimeRouter::new();
    let (stop, shutdown) = tokio::sync::watch::channel(false);
    // It ends by itself, and never by a shutdown.
    std::mem::forget(stop);
    reconcile_runtimes(&ctrl.hub, Some(store), &control, &router, &shutdown, GRACE)
}

async fn main_store(store: &Store, id: &str) -> (NoticeDeliveryState, Option<String>) {
    let id = format!("call-notice:{id}");
    let row = store.call_notice_by_parent_completion_id("p", &id).await;
    let row = row.unwrap().unwrap();
    (row.state, row.reason)
}

/// Until the end of the turn is in the transcript.
async fn turn_is_judged(ctrl: &TestController, store: &Store) {
    let ended = async {
        loop {
            let all = store.load_all().await.unwrap();
            let stopped = all[0].events.iter().any(|one| {
                let status = match &one.event {
                    Event::Lifecycle { status, .. } => *status,
                    _ => return false,
                };
                matches!(
                    status,
                    Status::Interrupted | Status::Crashed | Status::Exited
                )
            });
            if stopped {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
    };
    tokio::time::timeout(Duration::from_secs(10), ended)
        .await
        .expect("the turn is judged");
    assert!(!ctrl.hub.runtime_reconciliation_pending());
}

/// The order of a start: nothing settles a notice before the move is decided, however
/// long the Home takes to open. These are open, so they stay, and the main Store goes on
/// as if nobody had asked for the move.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_opens_slowly_holds_the_notices_until_the_move_is_decided() -> Result<()> {
    // Without a move nothing waits, and the main Store settles its own.
    let (store, root) = setup_store("slow-home-main").await;
    working(&store).await;
    let ctrl = TestController::start(&store).await;
    judge(&ctrl, &store).await?;
    turn_is_judged(&ctrl, &store).await;
    let stopped = Some("worker_stopped".to_owned());
    assert_eq!(
        main_store(&store, "arrived").await,
        (NoticeDeliveryState::Unknown, stopped)
    );
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);

    let (store, root) = setup_store("slow-home").await;
    working(&store).await;
    let hold = store.hold_notices()?;
    let mut ctrl = TestController::start(&store).await;
    let judged = judge(&ctrl, &store);
    // The Home takes much longer than the workers have.
    tokio::time::sleep(GRACE * 6).await;
    assert!(ctrl.hub.runtime_reconciliation_pending());
    assert!(!judged.is_finished());
    for id in ["arrived", "lost", "unsent"] {
        let (state, reason) = main_store(&store, id).await;
        let arrived = id == "arrived";
        assert_eq!(state == NoticeDeliveryState::Accepted, arrived, "{id}");
        assert_eq!(reason, None, "{id}");
    }
    let unsent = Some("call-notice:unsent");
    let gate = before_notice_dispatch_in(&ctrl.hub, Some(&store), "p", unsent).await;
    assert!(matches!(gate, DispatchGate::Requeue(_)), "{gate:?}");

    let home = Home::open(&store).await?;
    let path = home.dir.path();
    let refused = store
        .move_notices_for_test(&hold, path, home.host.ledger(), &floor(path))
        .await;
    let refused = format!("{:#}", refused.unwrap_err());
    assert!(refused.contains("is not over"), "{refused}");
    home.sends_nothing();
    assert!(ctrl.hub.runtime_reconciliation_pending());
    drop(hold);
    judged.await?;
    turn_is_judged(&ctrl, &store).await;
    let stopped = Some("worker_stopped".to_owned());
    assert_eq!(
        main_store(&store, "arrived").await,
        (NoticeDeliveryState::Unknown, stopped)
    );
    home.sends_nothing();
    hub_is_quiet(&mut ctrl);
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
