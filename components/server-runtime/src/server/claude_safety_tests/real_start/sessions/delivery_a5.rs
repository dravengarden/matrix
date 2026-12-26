//! A start from a copy that does not know what was sent since.
use super::prompts::{asked, asleep, resume, say, send_now, signed_in};
use super::*;
use crate::core::settings_keys::SESSION_QUEUE_PAUSED_PREFIX;
use crate::server::background_commands::leased::{self, tests as commands};
use crate::server::background_commands::reconcile::recover_unsettled_notices;
use crate::server::managed_calls::cancel_call;
use crate::server::managed_calls::leased::tests as made_up;
use crate::server::managed_calls::made_up_launches::{approved_in, asks_in, launches};
use crate::server::managed_calls::runner::gets_a_runner;
use crate::server::send_delivery;

fn files(dir: &Path) -> [(PathBuf, PathBuf); 2] {
    [
        (dir.join("matrix.sqlite"), dir.join("main.copy")),
        (state(dir).join("home.sqlite3"), dir.join("ledger.copy")),
    ]
}

fn copies(dir: &Path) {
    for (file, copy) in files(dir) {
        let db = Connection::open(file).unwrap();
        db.execute("VACUUM INTO ?", [copy.to_str().unwrap()])
            .unwrap();
    }
}

/// Files of their own: a connection of the Controller before may still close, and would
/// write into the old ones.
fn put_back(dir: &Path) {
    for (file, copy) in files(dir) {
        for end in ["-wal", "-shm"] {
            let _ = std::fs::remove_file(format!("{}{end}", file.display()));
        }
        let new = file.with_extension("new");
        std::fs::copy(copy, &new).unwrap();
        std::fs::rename(new, file).unwrap();
    }
}

/// In the copy nothing but the hold keeps the queue of the Hub.
fn copy_goes_on(dir: &Path) {
    let db = Connection::open(&files(dir)[0].1).unwrap();
    let key = format!("{SESSION_QUEUE_PAUSED_PREFIX}{MOVED}");
    let resumed = "UPDATE settings SET value='false' WHERE key=?";
    db.execute(resumed, [key]).unwrap();
}

/// The turn of what waits is over, and the session takes the next prompt.
async fn sent_once(controller: &HubController, machine: &Machine) -> usize {
    assert!(machine.wait_for(1).await, "{}", controller.explain().await);
    machine.echo(MOVED, "waits", "waits");
    machine.finish(MOVED);
    until("the turn ends", async || {
        controller.hub().handover_refusal(MOVED).is_none()
    })
    .await;
    machine.settled().await.len()
}

/// What waits, without the timer: it can fall due before the copy or after it.
fn written(controller: &HubController) -> [Vec<String>; 2] {
    let mut all = items(controller);
    all[0].retain(|id| !id.starts_with("__wake__"));
    all
}

/// Offered to the running turn. The receipt, for who sent it.
async fn steers(controller: &HubController, caller: RequestCaller, id: &str) -> Value {
    let request = json!({"text": id, "delivery": "current_turn", "operation": id});
    let request = serde_json::from_value(request).unwrap();
    let state = Arc::clone(controller.state());
    let answer = send_delivery::submit(state, MOVED.into(), caller, request).await;
    let body = axum::body::to_bytes(answer.into_body(), 4_096).await;
    serde_json::from_slice(&body.unwrap()).unwrap()
}

/// The queue, a timer that fell due, a call that ran and one that was approved are all
/// from the copy. Whatever anybody does while the session is held, and at its release,
/// nothing of it leaves. After that only a person sends the first prompt, once the worker
/// from before the restore is gone: the copy lacks events of it, so it gets nothing more.
#[test]
fn delivery_a5_after_a_restore_nothing_leaves_until_a_person_has_released_and_resumed() {
    in_pairs([false, true], |home| {
        let case = format!("actor={home}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, true);
        // An actor takes this along.
        asleep(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            if home {
                shifts(&controller, dir, "home").await;
            }
            let state = controller.state();
            made_up::run_in(state, MOVED, "ran").await;
            let asked = asks_in(state, MOVED, "approved").await;
            approved_in(state, MOVED, &asked).await;
            let due = crate::server::automations::now_ms() + 3_000;
            controller
                .hub()
                .schedule_wakeup_at(MOVED, due, "wake".into());
            assert!(
                controller
                    .hub()
                    .store_barrier()
                    .unwrap()
                    .await
                    .unwrap()
                    .unwrap()
            );
            controller.end(End::Release).await;
        });
        gone(dir);
        asleep(dir);
        copies(dir);
        copy_goes_on(dir);
        let sent = process(async {
            let controller = runs(dir, &machine).await;
            resume(&controller).await;
            let sent = sent_once(&controller, &machine).await;
            controller.end(End::Crash).await;
            sent
        });
        gone(dir);
        let sent = sent.max(process(async { machine.settled().await.len() }));
        // What else had left ends as well, so only the hold keeps the rest.
        machine.finish_all();
        put_back(dir);

        let hold = process(async {
            let controller = runs(dir, &machine).await;
            let (hub, store, state) = (controller.hub(), controller.store(), controller.state());
            let held = store.delivery_hold().await.unwrap().expect(&case);
            assert_eq!(held.sessions, [MOVED], "{case}");
            let hold = held.hold.unwrap();
            assert_eq!(hub.is_actor_session(MOVED), home);
            nothing_leaves(&machine, sent).await;
            assert_eq!(hub.delivery_hold(MOVED).as_ref(), Some(&hold), "{case}");
            assert_eq!(written(&controller), waiting(), "{case}: it stays readable");
            // Whatever a person does, and new prompts wait as well.
            let resume = json!({"type": "set_paused", "paused": false});
            asked(&controller, &RequestCaller::Person, resume).await;
            send_now(&controller).await;
            say(&controller, "new").await;
            let force =
                json!({"type": "submit", "text": "at once", "cmid": "at once", "force": true});
            asked(&controller, &RequestCaller::Person, force).await;
            let person = steers(&controller, RequestCaller::Person, "steered").await;
            assert_eq!(person["status"], "not_delivered", "{case}: {person}");
            assert_eq!(person["reason"], "turn_unavailable", "{case}: {person}");
            let agent = steers(&controller, RequestCaller::agent("other"), "agent").await;
            assert_eq!(agent["error"], send_delivery::RESTORED, "{case}: {agent}");
            assert!(agent["reason"].is_null(), "{case}: {agent}");
            nothing_leaves(&machine, sent).await;
            until("the new prompts are shown", async || {
                written(&controller)[0].len() == 3
            })
            .await;
            // Nothing that was accepted before goes on.
            assert!(!gets_a_runner(state, MOVED, "ran").await, "{case}");
            assert!(launches(state).await.is_empty(), "{case}");
            let calls = store.calls_before_a_restore().await.unwrap();
            assert_eq!(calls.len(), 1, "{case}");
            let by = json!("person");
            let wrong = send_delivery::release_restored(state, MOVED, "restore:1", &by).await;
            assert!(wrong.is_err(), "{case}");
            assert_eq!(hub.delivery_hold(MOVED).as_ref(), Some(&hold));
            assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
            controller.end(End::Crash).await;
            hold
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let (hub, store, state) = (controller.hub(), controller.store(), controller.state());
            nothing_leaves(&machine, sent).await;
            let by = json!("person");
            let release = send_delivery::release_restored(state, MOVED, &hold, &by).await;
            release.unwrap();
            assert!(!store.restored_work_waits(), "{case}");
            nothing_leaves(&machine, sent).await;
            assert_eq!(hub.delivery_hold(MOVED), None, "{case}");
            assert!(hub.waits_for_person(MOVED), "{case}");
            assert_eq!(written(&controller)[0].len(), 3, "{case}");
            controller.end(End::Crash).await;
        });
        gone(dir);
        let machine = Machine::default();
        process(async {
            let controller = runs(dir, &machine).await;
            let (hub, store, state) = (controller.hub(), controller.store(), controller.state());
            assert_eq!(store.delivery_hold().await.unwrap(), None);
            nothing_leaves(&machine, 0).await;
            assert!(hub.waits_for_person(MOVED), "{case}");
            assert!(
                !gets_a_runner(state, MOVED, "ran").await,
                "{case}: never by itself"
            );
            assert!(launches(state).await.is_empty(), "{case}");
            let cancelled = cancel_call(state, MOVED, "ran").await.unwrap();
            assert!(cancelled.cancel_requested_at_ms.is_some(), "{case}");
            assert!(
                gets_a_runner(state, MOVED, "ran").await,
                "{case}: to stop it"
            );
            let (queue, _) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
            let first = queue[0].cmid.clone().unwrap();
            resume(&controller).await;
            // A worker that did not go to sleep is started only by an explicit send.
            if !machine.wait_within(1, Duration::from_secs(5)).await {
                let send = json!({"type": "request_send_queued", "id": queue[0].id, "cmid": "go"});
                assert!(asked(&controller, &RequestCaller::Person, send).await);
            }
            assert!(machine.wait_for(1).await, "{}", controller.explain().await);
            let sent = machine.settled().await;
            let sent: Vec<_> = sent.iter().map(|prompt| prompt.id.as_str()).collect();
            assert_eq!(sent, [first], "{case}");
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

/// In the copy the notice of one command is at the head of the queue, and the other
/// command still runs. The first notice has left since. After the restore the second
/// command ends as well, and neither notice leaves, also not by the release.
#[test]
fn delivery_a5_after_a_restore_no_notice_leaves_by_itself() {
    in_pairs([false, true], |home| {
        let case = format!("actor={home}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, false);
        // An actor takes this along.
        asleep(dir);
        let ids = process(async {
            let controller = runs(dir, &machine).await;
            let state = controller.state();
            let _host = commands::Machine::connect(state, commands::Says::Started);
            if home {
                shifts(&controller, dir, "home").await;
            }
            let head = commands::run_in(state, MOVED, "head").await;
            let runs = commands::run_in(state, MOVED, "runs").await;
            // The notice of an actor cannot leave without the Machine. The Hub would take
            // it out of the queue for that, so there a person has paused it.
            if home {
                controller.disconnect();
            } else {
                let hub = controller.hub();
                hub.set_paused(MOVED, true);
                assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
            }
            commands::ends(state, &head).await;
            let ids = [head, runs];
            until("the notice is at the head", async || {
                items(&controller)[0] == [commands::notice_of(&ids[0])]
            })
            .await;
            assert!(
                controller
                    .hub()
                    .store_barrier()
                    .unwrap()
                    .await
                    .unwrap()
                    .unwrap()
            );
            controller.end(End::Crash).await;
            ids
        });
        let notices = ids.clone().map(|id| commands::notice_of(&id));
        gone(dir);
        asleep(dir);
        copies(dir);
        copy_goes_on(dir);
        let sent = process(async {
            let controller = runs(dir, &machine).await;
            // A person wakes the worker.
            resume(&controller).await;
            assert!(machine.wait_for(1).await, "{}", controller.explain().await);
            let sent = machine.settled().await;
            assert_eq!(sent[0].id, notices[0], "{case}");
            controller.end(End::Crash).await;
            sent.len()
        });
        gone(dir);
        put_back(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let (hub, state) = (controller.hub(), controller.state());
            let _host = commands::Machine::connect(state, commands::Says::Started);
            nothing_leaves(&machine, sent).await;
            assert_eq!(items(&controller)[0], notices[..1], "{case}");
            commands::ends(state, &ids[1]).await;
            leased::follow_all(state).await;
            recover_unsettled_notices(state).await;
            nothing_leaves(&machine, sent).await;
            let hold = hub.delivery_hold(MOVED).expect(&case);
            let by = json!("person");
            let release = send_delivery::release_restored(state, MOVED, &hold, &by).await;
            release.unwrap();
            leased::follow_all(state).await;
            recover_unsettled_notices(state).await;
            nothing_leaves(&machine, sent).await;
            assert!(hub.waits_for_person(MOVED), "{case}");
            assert_eq!(items(&controller)[0], notices, "{case}: both are shown");
            controller.end(End::Crash).await;
        });
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            nothing_leaves(&machine, sent).await;
            assert_eq!(items(&controller)[0], notices, "{case}");
            controller.end(End::Release).await;
        });
        gone(dir);
    });
}

/// A restore that has nothing to hold, or only what is in the Trash, does not keep the
/// Controller down. What comes back from the Trash later is held.
#[test]
fn delivery_a5_after_a_restore_without_a_session_to_hold_the_start_works() {
    in_pairs([false, true], |trashed| {
        let case = format!("trashed={trashed}");
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        if trashed {
            signed_in(dir, &machine, true);
            asleep(dir);
        }
        let moved = [MOVED.to_owned()];
        process(async {
            let controller = runs(dir, &machine).await;
            if trashed {
                let (state, who) = (controller.state(), owner());
                let gone = session_trash::trash(state, &who, &[], &moved).await;
                gone.unwrap();
            }
            assert!(
                controller
                    .hub()
                    .store_barrier()
                    .unwrap()
                    .await
                    .unwrap()
                    .unwrap()
            );
            controller.end(End::Release).await;
        });
        gone(dir);
        copies(dir);
        copy_goes_on(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            assert_eq!(controller.store().delivery_hold().await.unwrap(), None);
            controller.end(End::Release).await;
        });
        gone(dir);
        put_back(dir);
        for start in 0..3 {
            process(async {
                let controller = runs(dir, &machine).await;
                let (hub, state) = (controller.hub(), controller.state());
                assert_eq!(controller.store().every_session_held(), None, "{case}");
                if trashed {
                    assert_eq!(hub.session_is_trashed(MOVED), start < 2, "{case} {start}");
                    if start == 1 {
                        session_trash::restore(state, &owner(), &[], &moved).unwrap();
                        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
                    }
                    if start > 0 {
                        let resume = json!({"type": "set_paused", "paused": false});
                        asked(&controller, &RequestCaller::Person, resume).await;
                        assert!(hub.delivery_hold(MOVED).is_some(), "{case} {start}");
                    }
                }
                nothing_leaves(&machine, 0).await;
                controller.end(End::Release).await;
            });
            gone(dir);
        }
    });
}

/// Nothing was restored: the first start with a Home, the ones after it and the one after
/// a crash hold nothing, and the work of the session waits as before.
#[test]
fn delivery_a5_ordinary_starts_in_a_row_hold_nothing() {
    in_pairs([false, true], |home| {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        signed_in(dir, &machine, true);
        asleep(dir);
        let ends = [End::Release, End::Crash, End::Release, End::Release];
        for (start, end) in ends.into_iter().enumerate() {
            let case = format!("actor={home} start={start}");
            process(async {
                let controller = runs(dir, &machine).await;
                if home && start == 0 {
                    shifts(&controller, dir, "home").await;
                }
                let store = controller.store();
                assert!(store.was_never_restored(), "{case}");
                assert_eq!(store.delivery_hold().await.unwrap(), None, "{case}");
                assert_eq!(store.every_session_held(), None, "{case}");
                assert_eq!(controller.hub().delivery_hold(MOVED), None, "{case}");
                assert_eq!(items(&controller), waiting(), "{case}");
                nothing_leaves(&machine, 0).await;
                controller.end(end).await;
            });
            gone(dir);
        }
    });
}
