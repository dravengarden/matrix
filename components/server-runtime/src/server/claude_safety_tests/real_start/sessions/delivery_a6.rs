//! Existing paused sessions outside the trial. A trial return must instead
//! refuse nonempty queues, so these are storage cuts only.
use super::*;

fn intact(controller: &HubController, actor: bool) {
    let hub = controller.hub();
    assert_eq!(hub.is_actor_session(MOVED), actor);
    assert!(!hub.is_left_out(MOVED));
    assert_eq!(items(controller), waiting());
    let (queue, drafts) = hub.queue_and_drafts(MOVED, |_| true).unwrap();
    assert_eq!(queue[0].text, "waits");
    assert_eq!(drafts[0].text, "a draft");
}

fn cut(to: &str, point: &str, actor: bool) {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    if to == "main" {
        process(async {
            let controller = runs(dir, &machine).await;
            shifts(&controller, dir, "home").await;
            controller.end(End::Release).await;
        });
    }
    gone(dir);
    killed(dir, to, point);
    for restart in 0..2 {
        gone(dir);
        process(async {
            let controller = runs(dir, &machine).await;
            let target = to == "home";
            intact(&controller, if restart == 0 { actor } else { target });
            if restart == 0 {
                // Retry the original direction even if the reply alone was lost.
                let operation = moves(&controller, dir);
                let result = run(&operation, json!({"to": to,"sessions":[MOVED]})).await;
                operation.shutdown().await;
                if target != actor {
                    assert_eq!(result["moved"], json!([MOVED]), "{point} {result}");
                }
                intact(&controller, target);
            }
            nothing_leaves(&machine, 0).await;
            controller.end(End::Crash).await;
        });
    }
    gone(dir);
    let (_, _, mark) = stored(dir);
    assert_eq!(
        mark.is_some_and(|m| m.contains("moved")),
        to == "home",
        "{point}"
    );
}

#[test]
fn delivery_a6_move_keeps_full_bodies_after_losing_the_reply() {
    in_pairs(
        [
            ("after the session mark", false),
            ("after the session commit", true),
        ],
        |(point, actor)| cut("home", point, actor),
    );
}

#[test]
fn delivery_a6_return_keeps_full_bodies_after_losing_the_reply() {
    in_pairs(
        [
            ("after the session export", true),
            ("after the return mark", true),
            ("after the return commit", false),
        ],
        |(point, actor)| cut("main", point, actor),
    );
}

// Hold the real SQLite writer. Even a synchronous reader of the Hub must
// see no draft in the interval in which a save cannot have committed.
#[test]
fn delivery_a6_park_is_invisible_until_saved() {
    use crate::store::background_commands::completion_id_for_bg_command;
    let dir = tempfile::tempdir().unwrap();
    let machine = Machine::default();
    let body = "completion awaiting proof";
    process(async {
        let controller = HubController::start(dir.path(), &machine).await;
        controller.add_session_of(CODEX, MOVED).await;
        let hub = controller.hub();
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        let db = Connection::open(dir.path().join("matrix.sqlite")).unwrap();
        let drafts = || {
            db.query_row(
                "SELECT coalesce(drafts,'[]') FROM sessions WHERE id=?",
                [MOVED],
                |row| row.get::<_, String>(0),
            )
            .unwrap()
        };
        let before = drafts();
        let visible = || {
            hub.queue_and_drafts(MOVED, |_| true)
                .unwrap()
                .1
                .iter()
                .filter(|item| item.text == body)
                .count()
        };
        assert_eq!(visible(), 0);
        db.execute_batch("BEGIN IMMEDIATE").unwrap();
        let id = completion_id_for_bg_command("finished");
        hub.park_recovery_draft(MOVED, body.to_owned(), vec![], Some(id));
        let during = visible();
        assert_eq!(drafts(), before);
        db.execute_batch("COMMIT").unwrap();
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        let stored = drafts();
        let after = visible();
        controller.end(End::Release).await;
        assert_eq!(during, 0, "draft shown before the SQLite commit");
        assert_eq!(stored.matches(body).count(), 1);
        assert_eq!(after, 1);
    });
    gone(dir.path());
}

async fn widget(controller: &HubController, cmid: &str) -> String {
    use crate::store::session_widgets::{
        PublishOutcome, WriteExtras, interactions::StoredInteraction,
    };
    let store = controller.store();
    let document = json!({"title":"choose","root":{"type":"divider"}});
    let write = store.widget_write_now(MOVED).await.unwrap();
    let saved = store
        .publish_session_widget(&write, cmid, &document, 1, WriteExtras::default())
        .await
        .unwrap();
    assert!(matches!(saved, PublishOutcome::Committed(_)));
    drop(write);
    let message = format!("Yes to {cmid}");
    let click = StoredInteraction {
        cmid: cmid.into(),
        revision: 1,
        node_id: cmid.into(),
        group_key: format!("node:{cmid}"),
        signature: "seen".into(),
        labels: vec!["Yes".into()],
        message: message.clone(),
        created_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let write = store.widget_write_now(MOVED).await.unwrap();
    assert!(
        store
            .record_widget_interaction(&write, cmid, &click)
            .await
            .unwrap()
            .is_some()
    );
    message
}

// Enter through the actual client boundary. A refused producer must not
// obtain an acceptance receipt or leave a queue item, even while paused.
#[test]
fn delivery_a6_rejects_other_producers_before_intake() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path();
    let machine = Machine::default();
    process(seeded(path, &machine));
    process(prepared(path, &machine, true));
    let mut admitted = vec![];
    for boot in 0..2 {
        process(async {
            let controller = runs(path, &machine).await;
            if boot == 0 {
                shifts(&controller, path, "home").await;
            }
            assert!(controller.hub().is_actor_session(MOVED));
            let cases = [
                ("widget", RequestCaller::Person, Place::Back),
                ("automation", RequestCaller::Automation, Place::Back),
                ("peer", RequestCaller::agent(OTHER), Place::Back),
                ("self", RequestCaller::agent(MOVED), Place::Back),
                ("next", RequestCaller::Person, Place::Next),
                ("first", RequestCaller::Person, Place::First),
                ("now", RequestCaller::Person, Place::Now),
            ];
            for (name, caller, place) in cases {
                let cmid = format!("{name}-{boot}");
                let message = if name == "widget" {
                    widget(&controller, &cmid).await
                } else {
                    cmid.clone()
                };
                let said = submit(
                    controller.state(),
                    &caller,
                    MOVED,
                    (message, Vec::new()),
                    Some(cmid.clone()),
                    place,
                )
                .await;
                if !matches!(said, Admission::Refused(_))
                    || items(&controller).iter().any(|rows| rows.contains(&cmid))
                {
                    admitted.push((cmid, said));
                }
            }
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(path);
    }
    assert!(admitted.is_empty(), "unsupported intake {admitted:?}");
}

#[derive(Clone, Copy, Debug)]
enum CopyBack {
    Neither,
    Main,
    Ledger,
    Both,
}

fn restored(which: CopyBack, actor: bool) {
    use super::prompts::{asleep, signed_in};
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    signed_in(dir, &machine, true);
    asleep(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        if actor {
            shifts(&controller, dir, "home").await;
        }
        intact(&controller, actor);
        controller.end(End::Release).await;
    });
    gone(dir);
    let main = dir.join("matrix.sqlite");
    let ledger = state(dir).join("home.sqlite3");
    let backup = tempfile::tempdir().unwrap();
    let copy = |db: &Path, to: &Path| {
        Connection::open(db)
            .unwrap()
            .execute("VACUUM INTO ?", [to.to_str().unwrap()])
            .unwrap();
    };
    let old_main = backup.path().join("main");
    let old_ledger = backup.path().join("ledger");
    copy(&main, &old_main);
    copy(&ledger, &old_ledger);
    // Advance both start witnesses. The ownership generation of the
    // session stays fixed. Nobody has made a restore choice.
    process(async {
        let controller = runs(dir, &machine).await;
        assert!(controller.store().delivery_hold().await.unwrap().is_none());
        controller.end(End::Release).await;
    });
    gone(dir);
    let restore = |old: &Path, file: &Path| {
        let db = Connection::open(file).unwrap();
        db.execute_batch("PRAGMA wal_checkpoint(TRUNCATE)").unwrap();
        drop(db);
        std::fs::copy(old, file).unwrap();
    };
    if matches!(which, CopyBack::Main | CopyBack::Both) {
        restore(&old_main, &main);
    }
    if matches!(which, CopyBack::Ledger | CopyBack::Both) {
        restore(&old_ledger, &ledger);
    }
    let expected = !matches!(which, CopyBack::Neither);
    let mut observed = vec![];
    for boot in 0..2 {
        process(async {
            let controller = runs(dir, &machine).await;
            let held = controller.store().delivery_hold().await.unwrap().is_some();
            observed.push(held);
            assert_eq!(controller.hub().is_actor_session(MOVED), actor);
            if boot == 0 {
                if actor {
                    let said = submit(
                        controller.state(),
                        &RequestCaller::Person,
                        MOVED,
                        ("new text".into(), vec![]),
                        Some("new".into()),
                        Place::Back,
                    )
                    .await;
                    assert_eq!(said, Admission::Accepted);
                } else {
                    controller.submit(MOVED, "new", "new text").await;
                    assert!(
                        controller
                            .hub()
                            .store_barrier()
                            .unwrap()
                            .await
                            .unwrap()
                            .unwrap()
                    );
                }
            }
            until("both messages visible", async || {
                items(&controller)[0].len() == 2
            })
            .await;
            let (queue, _) = controller.hub().queue_and_drafts(MOVED, |_| true).unwrap();
            assert_eq!(
                queue.iter().map(|q| q.text.as_str()).collect::<Vec<_>>(),
                ["waits", "new text"]
            );
            nothing_leaves(&machine, 0).await;
            controller.end(End::Release).await;
        });
        gone(dir);
    }
    assert_eq!(observed, [expected; 2], "{which:?} actor={actor}");
}

#[test]
fn delivery_a6_clean_restart_does_not_hold() {
    in_pairs([false, true], |actor| restored(CopyBack::Neither, actor));
}

#[test]
fn delivery_a6_main_restore_keeps_new_prompts_visible() {
    in_pairs([false, true], |actor| restored(CopyBack::Main, actor));
}

#[test]
fn delivery_a6_ledger_restore_keeps_new_prompts_visible() {
    in_pairs([false, true], |actor| restored(CopyBack::Ledger, actor));
}

#[test]
fn delivery_a6_pair_restore_keeps_new_prompts_visible() {
    in_pairs([false, true], |actor| restored(CopyBack::Both, actor));
}
