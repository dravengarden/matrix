//! A start that finds open notices: the import and the recovery on the actors,
//! against what is recorded for the main Store.
use std::{
    path::Path,
    sync::{Arc, atomic::AtomicUsize},
    time::Duration,
};

use anyhow::Result;
use serde_json::json;

use super::recovery_tests::{
    CALL_NOTICES, PEER_NOTICES, call_cases, call_ids, own, peer_cases, peer_ids, queue_row, queued,
    recorded, set_parent, stored, user_chunk,
};
use super::tests::{TestController, admit_and_complete_call, insert_parent, setup_store};
use super::*;
use crate::{
    actor_runtime::tests::{
        Host,
        notices::{Decides, calls::calls_home, session, settle},
    },
    core::Event,
    ledger_format,
    prompt_origin::DeliveryOrigin,
    server::{
        notice_actor::{Because, Command},
        startup_tasks::reconcile_runtimes,
    },
    store::{
        notices::{ledger as rows, start::NoticeHold},
        preferences::faults::failing_at,
    },
};

/// The Home of a start, which gets the notices.
struct Home {
    host: Arc<Host>,
    dir: tempfile::TempDir,
}

impl Home {
    async fn open(store: &Store) -> Result<Self> {
        let dir = tempfile::tempdir()?;
        let host = Arc::new(calls_home(dir.path()).await?);
        let text = json!({"schema": 1, "readerSchema": ledger_format::WORKFLOWS});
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
            .move_notices_for_test(hold, path, self.host.ledger(), &floor(path))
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

/// The number behind `name=`.
fn count(line: &str, name: &str) -> usize {
    let value = line.split(&format!("{name}=")).nth(1).unwrap();
    value.split(' ').next().unwrap().parse().unwrap()
}

/// Nothing goes to an agent through the Hub any more.
fn hub_is_quiet(ctrl: &mut TestController) {
    assert!(ctrl.dispatch_rx.try_recv().is_err());
}

/// The old rows still say that some were handed over. Nobody looks at them.
async fn actors_decide(hub: &Hub, store: &Store) {
    let later = now_ms() + 3_600_000;
    let decided = unanswered::settle_unanswered(hub, store, later, |_| false);
    assert_eq!(decided.await, 0);
}

#[tokio::test(flavor = "multi_thread")]
async fn imported_call_notices_are_recovered_as_recorded() -> Result<()> {
    let recorded = recorded(CALL_NOTICES);
    for crash in [
        None,
        Some("before the ledger commit"),
        Some("after the ledger commit"),
    ] {
        let (store, root) = setup_store("moved-calls").await;
        let hold = store.hold_notices()?;
        let cases = call_cases(&store).await;
        let mut ctrl = TestController::start(&store).await;
        for (index, (.., parent, _)) in cases.iter().enumerate() {
            set_parent(&ctrl.hub, &call_ids(index).0, parent);
        }
        // Whatever drains now meets the hold.
        while ctrl.dispatch_rx.try_recv().is_ok() {}
        let home = Home::open(&store).await?;
        let moved = match crash {
            Some(point) => failing_at(point, home.import(&store, &hold)).await,
            None => home.import(&store, &hold).await,
        };
        let stays = crash == Some("before the ledger commit");
        assert_eq!(moved.is_err(), stays, "{moved:?}");
        assert_eq!(store.notices_tell_themselves().await?, !stays);
        home.sends_nothing();
        drop(hold);
        if stays {
            // The recovery of today goes on with the old rows.
            recover_in(&ctrl.hub, &store).await;
            for (index, (events, state, parent, copy)) in cases.iter().enumerate() {
                let (session, id) = call_ids(index);
                let state = if *state == "owned" { "claimed" } else { state };
                let case = format!("{events} {state} {parent} {copy}");
                let (end, _) = recorded[case.as_str()].split_once(' ').unwrap();
                // Without the place of an echo no start looks at it again.
                let end = if state == "unknown" {
                    "Unknown/turn_unconfirmed@-"
                } else {
                    end
                };
                assert_eq!(stored(&store, &session, &id).await, end, "{case}");
            }
            settle(&home.host).await?;
            home.sends_nothing();
            ctrl.stop().await;
            let _ = std::fs::remove_dir_all(&root);
            continue;
        }

        // The second one is a start after a crash between a decision and the queue.
        for start in 0..2 {
            assert!(!recover_in(&ctrl.hub, &store).await);
            settle(&home.host).await?;
            hub_is_quiet(&mut ctrl);
            actors_decide(&ctrl.hub, &store).await;
            for (index, case) in cases.iter().enumerate() {
                let (events, state, parent, copy) = case;
                let (session, id) = call_ids(index);
                let case = format!("{events} {state} {parent} {copy}");
                assert_eq!(queued(&ctrl.hub, &session, &id), 0, "{crash:?} {case}");
                let told = home.told(&session);
                assert!(told.iter().all(|(notice, _)| *notice == id));
                let was = recorded[case.as_str()];
                let (end, _) = was.split_once(' ').unwrap();
                let sent = count(was, "queue") + count(was, "sent");
                match *state {
                    // No start has a claim of its own before the import, so this
                    // is one that the last Controller lost.
                    "owned" => {
                        let lost = format!("{events} claimed {parent} {copy}");
                        let (end, _) = recorded[lost.as_str()].split_once(' ').unwrap();
                        assert_eq!(home.stored(&session, &id), end, "{case}");
                        assert!(told.is_empty(), "{case}");
                    }
                    // Settled. Only the actor's own read of the transcript can
                    // still change it, see `the_rules_settle_the_notices_as_the_main_store_does`.
                    "unknown" => {
                        let end = "Unknown/turn_unconfirmed@-";
                        assert_eq!(home.stored(&session, &id), end, "{case}");
                        assert!(told.is_empty(), "{case}");
                    }
                    _ => {
                        assert_eq!(home.stored(&session, &id), end, "{case}");
                        let again = usize::from(end == "Enqueued/-@-" && sent > 0);
                        assert_eq!(told.len(), again, "{case}: {told:?}");
                    }
                }
            }
            if start == 0 {
                for (index, (.., copy)) in cases.iter().enumerate() {
                    let (session, id) = call_ids(index);
                    if *copy == "queued" {
                        let row = queue_row(&id, &DeliveryOrigin::cowboy("managed_call"));
                        store.update_pending(&session, &[row], &[]).await?;
                    }
                }
                ctrl.stop().await;
                ctrl = TestController::start(&store).await;
                for (index, (.., parent, _)) in cases.iter().enumerate() {
                    set_parent(&ctrl.hub, &call_ids(index).0, parent);
                }
                while ctrl.dispatch_rx.try_recv().is_ok() {}
            }
        }
        ctrl.stop().await;
        let _ = std::fs::remove_dir_all(&root);
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn imported_peer_notices_are_recovered_as_recorded() -> Result<()> {
    let recorded = recorded(PEER_NOTICES);
    let (store, root) = setup_store("moved-peers").await;
    let hold = store.hold_notices()?;
    let cases = peer_cases(&store, &["never", "sent", "returned"]).await;
    let mut ctrl = TestController::start(&store).await;
    for (index, (kind, ..)) in cases.iter().enumerate() {
        ctrl.hub.set_paused(&peer_ids(index, kind).0, true);
    }
    let home = Home::open(&store).await?;
    home.import(&store, &hold).await?;
    home.sends_nothing();
    drop(hold);
    for _ in 0..2 {
        // The ID of a client's message is not free, so those wait for a person.
        assert!(recover_in(&ctrl.hub, &store).await);
        settle(&home.host).await?;
        hub_is_quiet(&mut ctrl);
        for (index, (kind, dispatch, flight, copy)) in cases.iter().enumerate() {
            let (session, id) = peer_ids(index, kind);
            let case = format!("{kind} {dispatch} {flight} {copy}");
            let was = recorded[case.as_str()];
            let (end, _) = was.split_once(' ').unwrap();
            let now = home.stored(&session, &id);
            assert_eq!(now.split('@').next(), Some(end), "{case}");
            let foreign = ["client", "both"].contains(copy);
            let again = !foreign && end == "Enqueued/-" && count(was, "old") > 0;
            assert_eq!(home.told(&session).len(), usize::from(again), "{case}");
            if *copy == "client" {
                assert_eq!(queued(&ctrl.hub, &session, &id), 1, "{case}");
            } else if !foreign {
                let left = usize::from(*copy == "ours" && !again);
                assert_eq!(queued(&ctrl.hub, &session, &id), left, "{case}");
            }
        }
    }
    ctrl.stop().await;

    let (store, other) = setup_store("moved-peers-client").await;
    let hold = store.hold_notices()?;
    peer_cases(&store, &["client"]).await;
    let home = Home::open(&store).await?;
    let refused = home.import(&store, &hold).await.unwrap_err();
    assert!(format!("{refused:#}").contains("a message of a client has its ID"));
    assert!(!store.notices_tell_themselves().await?);
    for root in [root, other] {
        let _ = std::fs::remove_dir_all(&root);
    }
    Ok(())
}

/// An unsent notice of each other kind, and the claimed one of a workflow. All rows
/// of their work are left out.
const OTHERS: &str = "
    PRAGMA foreign_keys=OFF;
    INSERT INTO background_command_notices(completion_id,command_id,parent_session_id,
        clear_generation,state,notice_text,created_at_ms,updated_at_ms)
    VALUES ('bg-command-notice:c','c','p',0,'enqueued','command',30,30);
    INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
        clear_generation,state,notice_text,created_at_ms,updated_at_ms)
    VALUES ('workflow-notice:w','w','p',0,'enqueued','workflow',20,20);
    INSERT INTO workflow_notices(completion_id,workflow_id,parent_session_id,
        clear_generation,state,notice_text,dispatch_started_at_ms,created_at_ms,updated_at_ms)
    VALUES ('workflow-notice:lost','lost','p',0,'enqueued','lost',5,5,5);
    INSERT INTO approval_notices(completion_id,approval_id,parent_session_id,outcome,
        clear_generation,state,notice_text,created_at_ms,updated_at_ms)
    VALUES ('approval-notice:x','x','p','declined',0,'enqueued','approval',10,10);
    PRAGMA foreign_keys=ON;";

/// They keep their IDs and their order: first as they stand in the queue, then by
/// age. One that a worker may have is not told again, however old it is.
#[tokio::test]
async fn unsent_notices_keep_their_order_and_uncertain_ones_are_never_told() -> Result<()> {
    let (store, root) = setup_store("moved-order").await;
    insert_parent(&store, "p", "exited").await;
    store.execute_for_test(OTHERS).await?;
    admit_and_complete_call(&store, "p", "one", 40).await;
    let row = queue_row(
        "bg-command-notice:c",
        &DeliveryOrigin::cowboy("background_command"),
    );
    store.update_pending("p", &[row], &[]).await?;
    let hold = store.hold_notices()?;
    let mut ctrl = TestController::start(&store).await;
    ctrl.hub.set_paused("p", true);
    let home = Home::open(&store).await?;
    home.import(&store, &hold).await?;
    drop(hold);
    assert!(!recover_in(&ctrl.hub, &store).await);
    settle(&home.host).await?;
    hub_is_quiet(&mut ctrl);
    let told = home.told("p");
    let ids: Vec<_> = told.iter().map(|(id, _)| id.as_str()).collect();
    assert_eq!(
        ids,
        [
            "bg-command-notice:c",
            "approval-notice:x",
            "workflow-notice:w",
            "call-notice:one",
        ]
    );
    assert_eq!(told[0].1, "command");
    assert!(told[3].1.contains("one"), "{}", told[3].1);
    let lost = "workflow-notice:lost";
    assert_eq!(
        home.stored("p", lost),
        "Unknown/dispatch_unconfirmed@-",
        "it waits for its echo or a person"
    );
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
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
/// them stay as they are, in the Hub and in the main Store. The unsent one is told once
/// by its actor and the uncertain one never, also after a crash before the recovery.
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
        // Until the recovery has decided, a copy only waits.
        for id in COPIES {
            let gate = before_notice_dispatch_in(&ctrl.hub, Some(&store), "p", Some(id)).await;
            assert!(matches!(gate, DispatchGate::Requeue(_)), "{id}: {gate:?}");
        }
        for _ in 0..2 {
            assert!(!recover_in(&ctrl.hub, &store).await);
            settle(&home.host).await?;
            hub_is_quiet(&mut ctrl);
            assert_eq!(in_hub(&ctrl.hub), left);
            let told = home.told("p");
            let told: Vec<_> = told.iter().map(|(id, _)| id.as_str()).collect();
            assert_eq!(told, [COPIES[0]]);
            let lost = home.stored("p", COPIES[1]);
            assert_eq!(lost, "Unknown/dispatch_unconfirmed@-");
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
    for _ in 0..2 {
        assert!(recover_in(&ctrl.hub, &store).await, "it has to come again");
        settle(&home.host).await?;
        assert_eq!(in_hub(&ctrl.hub).0, rows(&copy));
    }
    drop(held);
    assert!(!recover_in(&ctrl.hub, &store).await);
    settle(&home.host).await?;
    assert_eq!(in_hub(&ctrl.hub).0, rows(&[]));
    hub_is_quiet(&mut ctrl);
    assert!(home.told("p").is_empty());
    assert_eq!(home.stored("p", lost), "Unknown/dispatch_unconfirmed@-");
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}

/// A result that is read between the import and the recovery.
#[tokio::test]
async fn a_notice_read_before_the_recovery_is_not_told() -> Result<()> {
    let (store, root) = setup_store("moved-read").await;
    insert_parent(&store, "p", "exited").await;
    for id in ["unsent", "lost"] {
        admit_and_complete_call(&store, "p", id, 1_000).await;
    }
    let lost = "call-notice:lost";
    store
        .begin_call_notice_dispatch("p", lost, "cmd", 2_000)
        .await?;
    let hold = store.hold_notices()?;
    let ctrl = TestController::start(&store).await;
    let home = Home::open(&store).await?;
    home.import(&store, &hold).await?;
    drop(hold);
    let actors = Decides(Arc::clone(&home.host), AtomicUsize::new(1_000));
    for id in ["unsent", "lost"] {
        let read = Command::Untell {
            notice: format!("call-notice:{id}"),
            subject: id.into(),
            because: Because::Read,
        };
        actors.give("p", &read).await?;
    }
    settle(&home.host).await?;
    assert_eq!(
        home.stored("p", "call-notice:unsent"),
        "Consumed/result_read@-"
    );
    // The session has never heard of this one and would say that it did not leave.
    assert_eq!(home.stored("p", lost), "Enqueued/-@-");
    assert!(!recover_in(&ctrl.hub, &store).await);
    settle(&home.host).await?;
    assert_eq!(home.stored("p", lost), "Consumed/result_read@-");
    assert!(home.told("p").is_empty());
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

/// The order of a start: the notices are in the Home before the end of a turn that
/// was cut off can settle one, however long the Home takes to open.
#[tokio::test(flavor = "multi_thread")]
async fn a_home_that_opens_slowly_gets_the_notices_first() -> Result<()> {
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
    home.import(&store, &hold).await?;
    home.sends_nothing();
    assert_eq!(home.stored("p", "call-notice:arrived"), "Accepted/-@7");
    assert!(ctrl.hub.runtime_reconciliation_pending());
    drop(hold);
    judged.await?;
    // The end of the turn is stored although the old rows cannot change any more.
    turn_is_judged(&ctrl, &store).await;
    let accepted = (NoticeDeliveryState::Accepted, None);
    assert_eq!(main_store(&store, "arrived").await, accepted);

    assert!(!recover_in(&ctrl.hub, &store).await);
    settle(&home.host).await?;
    hub_is_quiet(&mut ctrl);
    for (id, end) in [
        ("arrived", "Unknown/turn_unconfirmed@7"),
        ("lost", "Unknown/dispatch_unconfirmed@-"),
        ("unsent", "Enqueued/-@-"),
    ] {
        assert_eq!(home.stored("p", &format!("call-notice:{id}")), end);
    }
    let told = home.told("p");
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].0, "call-notice:unsent");
    ctrl.stop().await;
    let _ = std::fs::remove_dir_all(&root);
    Ok(())
}
