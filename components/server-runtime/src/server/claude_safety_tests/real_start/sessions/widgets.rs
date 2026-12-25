//! The widgets of a session whose queue is with its actor. They stay in the main
//! Store under its ID, where the Clear and the purge change them. The answers have
//! to be those of a session in the Hub.
use super::*;
use crate::core::Outbound;
use crate::server::client_commands;
use crate::server::client_commands::actor::{Admission, Place, submit};
use crate::store::session_widgets::interactions::StoredInteraction;
use crate::store::session_widgets::order::{OrderedWidgetWrite, WidgetAdmission};
use crate::store::session_widgets::{PublishOutcome, UpdateOutcome, WidgetWrite, WriteExtras};

fn document(title: &str) -> Value {
    json!({"title": title, "root": {"type": "divider"}})
}

async fn publish(controller: &HubController, write: &OrderedWidgetWrite, id: &str) -> String {
    let (store, document) = (controller.store(), document(id));
    let extras = WriteExtras::default();
    let said = store.publish_session_widget(write, id, &document, 1, extras);
    match said.await.unwrap() {
        PublishOutcome::Committed(widget) => widget.handle,
        PublishOutcome::Cleared => "cleared".into(),
        other => panic!("{other:?}"),
    }
}

/// Record a click as the HTTP endpoint does, under the message ID `cmid`.
async fn record(
    controller: &HubController,
    write: &OrderedWidgetWrite,
    widget: &str,
    cmid: &str,
) -> bool {
    let click = StoredInteraction {
        cmid: cmid.into(),
        revision: 1,
        node_id: cmid.into(),
        group_key: format!("node:{cmid}"),
        signature: "seen".into(),
        labels: vec!["Yes".into()],
        message: format!("Yes to {cmid}"),
        created_at_ms: chrono::Utc::now().timestamp_millis(),
    };
    let store = controller.store();
    let updated = store.record_widget_interaction(write, widget, &click).await;
    updated.unwrap().is_some()
}

/// Whoever has the queue gets the prompt.
async fn queue(controller: &HubController, message: String, cmid: String) -> bool {
    let (hub, caller) = (controller.hub(), RequestCaller::Person);
    if hub.is_actor_session(MOVED) {
        let (state, text) = (controller.state(), (message, Vec::new()));
        let said = submit(state, &caller, MOVED, text, Some(cmid), Place::Back).await;
        return matches!(said, Admission::Accepted | Admission::Repeated);
    }
    if !matches!(hub.ensure_resident(MOVED, "test").await, Ok(true)) {
        return false;
    }
    hub.submit(MOVED, message, Vec::new(), Some(cmid), &caller)
        .admitted()
}

async fn click(controller: &HubController, widget: &str, cmid: &str) {
    let write = controller.store().widget_write_now(MOVED).await.unwrap();
    assert!(record(controller, &write, widget, cmid).await);
    assert!(queue(controller, format!("Yes to {cmid}"), cmid.into()).await);
    let waits = saved(controller).await;
    assert!(waits[0].iter().any(|waits| waits == cmid), "{waits:?}");
}

/// The Hub shows a prompt only when it is stored. Until then a client sees it as
/// being saved, so a look at the queue may come too early.
async fn saved(controller: &HubController) -> [Vec<String>; 2] {
    until("the queue is stored", async || {
        match controller.hub().queue_resync(MOVED) {
            Some(Outbound::SyncPatch { value, .. }) => value.get("saving").is_none(),
            _ => false,
        }
    })
    .await;
    items(controller)
}

/// The person clicks once more, or a client repeats its request.
async fn again(controller: &HubController, cmids: &[String]) {
    let before = saved(controller).await;
    for cmid in cmids {
        assert!(queue(controller, format!("Yes to {cmid}"), cmid.clone()).await);
    }
    assert_eq!(saved(controller).await, before, "a click counts once");
}

/// What a start does with every click that no transcript shows. The Hub settles one
/// when it stores the queue; for an actor each one is given again.
async fn recover(controller: &HubController) -> Vec<String> {
    let store = controller.store();
    let mut given = Vec::new();
    for (admission, cmid, message) in store.undelivered_widget_decisions(0).await.unwrap() {
        assert_eq!(admission.session_id(), MOVED);
        let write = store.order_widget_write(&admission).await;
        if store
            .widget_prompt_deliverable(&write, &cmid)
            .await
            .unwrap()
        {
            assert!(queue(controller, message, cmid.clone()).await);
            given.push(cmid);
        }
    }
    given
}

/// Everything about the widgets, and what waits.
async fn seen(controller: &HubController) -> Value {
    let store = controller.store();
    let widgets = store.session_widgets(MOVED, None, true, 50).await.unwrap();
    let widgets: Vec<_> = widgets
        .iter()
        .map(|w| json!([w.widget_id, w.handle, w.revision, w.closed, w.document]))
        .collect();
    json!({
        "widgets": widgets,
        "clears": store.session_widget_generation(MOVED).await.unwrap(),
        "waits": saved(controller).await,
    })
}

/// Until the Hub and the actor, if there is one, are done with it.
async fn cleared(controller: &HubController) {
    let hub = controller.hub();
    until("the Clear is over", async || {
        let held = hub
            .actor_view(MOVED)
            .is_some_and(|view| view.clear.is_some());
        !held && !hub.clear_pending(MOVED)
    })
    .await;
}

async fn clear(controller: &HubController) {
    let store = controller.store();
    let before = store.session_widget_generation(MOVED).await.unwrap();
    let begun = client_commands::reset_session_command(controller.state(), MOVED.into());
    assert!(begun.is_break(), "{begun:?}");
    until("the main Store has cleared it", async || {
        store.session_widget_generation(MOVED).await.unwrap() == before + 1
    })
    .await;
    cleared(controller).await;
}

/// The writes that were admitted before a Clear and come after it.
async fn late(controller: &HubController, admitted: &WidgetAdmission) {
    let store = controller.store();
    let write = store.order_widget_write(admitted).await;
    assert_eq!(publish(controller, &write, "late").await, "cleared");
    assert!(!record(controller, &write, "a", "widget-late").await);
    let change = WidgetWrite::Document(document("late"));
    let said = store.update_session_widget(&write, "a", 2, change, 1, WriteExtras::default());
    assert_eq!(said.await.unwrap(), UpdateOutcome::Cleared);
    let old = store.widget_prompt_deliverable(&write, "widget-a").await;
    assert!(!old.unwrap(), "a cleared click is not given again");
}

fn rows(dir: &Path) -> i64 {
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let count = "SELECT (SELECT count(*) FROM session_widgets WHERE session_id=?1)
        + (SELECT count(*) FROM session_widget_clears WHERE session_id=?1)
        + (SELECT count(*) FROM session_widget_interactions WHERE session_id=?1)";
    db.query_row(count, [MOVED], |row| row.get(0)).unwrap()
}

/// Where the session is when it is deleted.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Way {
    /// It never moves.
    Hub,
    /// With its actor, for the second time.
    Actor,
    /// In the Hub, after its return.
    Back,
}

/// Widgets and clicks before and after the move, a Clear, late writes, a killed
/// Controller after each step, the way back, and the deletion.
fn story(way: Way) -> Vec<Value> {
    let actor = way != Way::Hub;
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    let mut told = Vec::new();
    let clicks = ["widget-a", "widget-b"].map(str::to_owned);
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let store = controller.store();
        let write = store.widget_write_now(MOVED).await.unwrap();
        assert_eq!(publish(&controller, &write, "a").await, "w1");
        drop(write);
        click(&controller, "a", "widget-a").await;
        let hub = controller.hub();
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        if actor {
            shifts(&controller, dir, "home").await;
        }
        told.push(seen(&controller).await);
        let write = store.widget_write_now(MOVED).await.unwrap();
        assert_eq!(publish(&controller, &write, "b").await, "w2");
        let change = WidgetWrite::Document(document("changed"));
        let said = store.update_session_widget(&write, "a", 1, change, 2, WriteExtras::default());
        assert!(matches!(said.await.unwrap(), UpdateOutcome::Committed(_)));
        drop(write);
        click(&controller, "b", "widget-b").await;
        recover(&controller).await;
        again(&controller, &clicks).await;
        told.push(seen(&controller).await);
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        assert_eq!(controller.hub().is_actor_session(MOVED), actor);
        recover(&controller).await;
        again(&controller, &clicks).await;
        told.push(seen(&controller).await);
        let admitted = controller.store().admit_widget_write(MOVED).await.unwrap();
        clear(&controller).await;
        late(&controller, &admitted).await;
        assert!(recover(&controller).await.is_empty());
        told.push(seen(&controller).await);
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let store = controller.store();
        assert!(recover(&controller).await.is_empty());
        told.push(seen(&controller).await);
        let write = store.widget_write_now(MOVED).await.unwrap();
        // The number goes on, as the cleared ones keep theirs.
        assert_eq!(publish(&controller, &write, "c").await, "w3");
        drop(write);
        told.push(seen(&controller).await);
        if actor {
            shifts(&controller, dir, "main").await;
        }
        told.push(seen(&controller).await);
        assert!(recover(&controller).await.is_empty());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Crash).await;
    });
    gone(dir);
    process(async {
        let controller = runs(dir, &machine).await;
        let (state, hub) = (controller.state(), controller.hub());
        assert!(recover(&controller).await.is_empty());
        assert!(hub.ensure_resident(MOVED, "test").await.unwrap());
        told.push(seen(&controller).await);
        if way == Way::Actor {
            shifts(&controller, dir, "home").await;
        }
        let deleted = [MOVED.to_owned()];
        let trashed = session_trash::trash(state, &owner(), &[], &deleted).await;
        trashed.unwrap();
        session_trash::delete_now(state, MOVED).unwrap();
        until("it is deleted", async || {
            session_trash::retention_pass(state, 0).await;
            hub.session_info(MOVED).is_none()
        })
        .await;
        assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
    assert!(rows(dir) > 0, "the retention still holds");
    let db = Connection::open(dir.join("matrix.sqlite")).unwrap();
    let long_ago = "UPDATE sessions SET deleted_at_ms=1 WHERE id=?";
    assert_eq!(db.execute(long_ago, [MOVED]).unwrap(), 1);
    drop(db);
    process(async {
        let controller = runs(dir, &machine).await;
        until("it is purged", async || {
            controller.store().purge_deleted(3).await.unwrap();
            rows(dir) == 0
        })
        .await;
        controller.end(End::Release).await;
    });
    gone(dir);
    told
}

#[test]
fn widgets_answer_alike_while_an_actor_has_their_session() {
    let hub = story(Way::Hub);
    assert_eq!(hub.len(), 8);
    assert_eq!(hub[3]["widgets"], json!([]), "cleared");
    assert_eq!(hub[3]["clears"], json!(1));
    for way in [Way::Actor, Way::Back] {
        for (step, (hub, moved)) in hub.iter().zip(story(way)).enumerate() {
            assert_eq!(hub, &moved, "{way:?}, step {step}");
        }
    }
}

/// Widgets and clicks that come while the session moves, at many moments of it. No
/// widget is lost, and each click waits exactly once afterwards.
#[test]
fn a_click_during_a_move_waits_once() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(seeded(dir, &machine));
    process(prepared(dir, &machine, true));
    process(async {
        let controller = runs(dir, &machine).await;
        let moves = moves(&controller, dir);
        let mut expected = waiting()[0].clone();
        for (round, delay) in [0, 1, 2, 4, 8, 16, 32, 64].into_iter().enumerate() {
            let to = if round % 2 == 0 { "home" } else { "main" };
            let (widget, cmid) = (format!("w-{round}"), format!("widget-{round}"));
            let shift = async {
                for _ in 0..20 {
                    let done = run(&moves, json!({"to": to, "sessions": [MOVED]})).await;
                    if done["moved"] == json!([MOVED]) {
                        return;
                    }
                }
                panic!("it does not move {to}");
            };
            let person = async {
                tokio::time::sleep(Duration::from_millis(delay)).await;
                let write = controller.store().widget_write_now(MOVED).await.unwrap();
                let handle = publish(&controller, &write, &widget).await;
                assert_eq!(handle, format!("w{}", round + 1));
                assert!(record(&controller, &write, &widget, &cmid).await);
                // Refused in between, and then it is given again.
                queue(&controller, format!("Yes to {cmid}"), cmid.clone()).await
            };
            tokio::join!(shift, person);
            assert_eq!(controller.hub().is_actor_session(MOVED), to == "home");
            expected.push(cmid);
            for _ in 0..2 {
                recover(&controller).await;
                until("every click waits", async || {
                    items(&controller)[0].len() >= expected.len()
                })
                .await;
                assert_eq!(items(&controller)[0], expected, "round {round}");
                again(&controller, &expected[1..]).await;
            }
        }
        moves.shutdown().await;
        nothing_leaves(&machine, 0).await;
        controller.end(End::Release).await;
    });
    gone(dir);
}

/// The Controller ends after the actor holds its queue for a Clear, with or without
/// the commit of the main Store. The next start ends the hold, and the widgets are as
/// that Store says.
#[test]
fn a_clear_that_is_cut_off_holds_no_queue_and_brings_no_widget_back() {
    for committed in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (dir, machine) = (directory.path(), Machine::default());
        process(seeded(dir, &machine));
        process(prepared(dir, &machine, true));
        process(async {
            let controller = runs(dir, &machine).await;
            shifts(&controller, dir, "home").await;
            let store = controller.store();
            let write = store.widget_write_now(MOVED).await.unwrap();
            assert_eq!(publish(&controller, &write, "a").await, "w1");
            drop(write);
            let operation = "request/cut-off".to_owned();
            give(&controller, Rule::Clear { operation }).await;
            if committed {
                store.clear_events(MOVED, 0).await.unwrap();
            }
            controller.end(End::Crash).await;
        });
        for how in [End::Crash, End::Release] {
            gone(dir);
            process(async {
                let controller = runs(dir, &machine).await;
                cleared(&controller).await;
                let now = seen(&controller).await;
                assert_eq!(now["clears"], json!(i64::from(committed)));
                let left = now["widgets"].as_array().unwrap().len();
                assert_eq!(left, usize::from(!committed));
                assert_eq!(now["waits"], json!(waiting()));
                nothing_leaves(&machine, 0).await;
                controller.end(how).await;
            });
        }
        gone(dir);
    }
}
