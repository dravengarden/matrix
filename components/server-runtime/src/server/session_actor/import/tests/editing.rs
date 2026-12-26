//! A row that a client edits, while its session changes hands.
use std::time::Duration;

use super::*;
use crate::core::wait_reason::NOT_STORED;
use crate::{core::SessionMark, matrix_session_rules::session::Editor, scheduler::ScheduleCmd};

/// A recovery draft: the Hub and the actor have different IDs for it.
const ROW: &str = "recovery-q9";
const ITEM: &str = "q9";

impl Desk {
    fn edit(&self, row: &str) -> u64 {
        (self.hub).set_queue_editing_with_token(S, Some(row.into()), Some("tab".into()))
    }

    /// What a client sees: the open row and its token.
    fn open_row(&self) -> (Value, Value) {
        let shown = json!(self.hub.queue_resync(S).unwrap());
        let value = &shown["value"];
        (value["editing"].clone(), value["editing_token"].clone())
    }

    /// What the Hub sees reaches the actors.
    fn report(&self) {
        let reports = Reports::new(Arc::clone(&self.host), SCOPE.to_owned(), self.hub.clone());
        tokio::spawn(reports.run(self.stop.subscribe()));
    }

    async fn until_nothing_is_open(&self) {
        let closed = async {
            while self.open_row() != (Value::Null, Value::Null) {
                tokio::time::sleep(Duration::from_millis(10)).await;
            }
        };
        let closed = tokio::time::timeout(Duration::from_secs(20), closed).await;
        assert!(closed.is_ok(), "the row is held for good");
    }
}

fn open() -> (Value, Value) {
    (json!(ROW), json!("tab"))
}

#[tokio::test]
async fn an_open_row_stays_open_on_both_ways() {
    let mut desk = Desk::new(full()).await;
    let number = desk.edit(ROW);
    for _ in 0..2 {
        desk.moves().to_actor(S).await.unwrap();
        let state = desk.state();
        let (id, token) = (ITEM.to_owned(), Some("tab".to_owned()));
        assert_eq!(state.editing, Some(Editor { id, token }));
        assert_eq!(state.editing_epoch, number);
        assert_eq!(desk.open_row(), open());
        desk.moves().to_hub(S).await.unwrap();
        assert_eq!(desk.open_row(), open());
    }
    assert!(desk.hub.release_queue_editing_if_epoch(S, ROW, number));
    assert_eq!(desk.open_row(), (Value::Null, Value::Null));
    desk.nothing_left();
    desk.end().await;
}

/// The number that a client got from one side counts on the other one.
#[tokio::test]
async fn a_client_that_is_gone_releases_its_row_wherever_the_session_is() {
    let mut desk = Desk::new(full()).await;
    desk.report();
    let number = desk.edit(ROW);
    desk.moves().to_actor(S).await.unwrap();
    desk.hub.release_edit(S, ROW.into(), number);
    desk.until_nothing_is_open().await;

    let rule = Rule::Edit {
        id: Some(ITEM.into()),
        token: Some("tab".into()),
    };
    desk.give(rule, None).await.unwrap();
    let number = desk.state().editing_epoch;
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.open_row(), open());
    desk.hub.release_edit(S, ITEM.into(), number);
    assert_eq!(desk.open_row(), (Value::Null, Value::Null));
    desk.nothing_left();
    desk.end().await;
}

#[tokio::test]
async fn an_old_number_never_releases_a_newer_editor() {
    let mut desk = Desk::new(full()).await;
    let old = desk.edit(ROW);
    // Nothing is open when it moves, but the numbers go on.
    assert!(desk.hub.release_queue_editing_if_epoch(S, ROW, old));
    desk.moves().to_actor(S).await.unwrap();
    let rule = Rule::Edit {
        id: Some(ITEM.into()),
        token: None,
    };
    desk.give(rule, None).await.unwrap();
    let actors = desk.state().editing_epoch;
    assert!(actors > old);
    let late = Rule::AbandonEdit {
        id: ITEM.into(),
        epoch: old,
    };
    assert!(desk.give(late, None).await.is_err());
    let close = Rule::AbandonEdit {
        id: ITEM.into(),
        epoch: actors,
    };
    desk.give(close, None).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert!(desk.edit(ROW) > actors);
    for number in [old, actors] {
        assert!(!desk.hub.release_queue_editing_if_epoch(S, ROW, number));
    }
    assert_eq!(desk.open_row(), open());
    desk.nothing_left();
    desk.end().await;
}

/// It goes to neither side in this moment, and must not be lost.
#[tokio::test]
async fn a_release_during_a_move_reaches_whoever_has_the_session_then() {
    for moves in [false, true] {
        let mut desk = Desk::new(full()).await;
        desk.report();
        let number = desk.edit(ROW);
        let fenced = desk.moves().fence(S).await.unwrap();
        desk.hub.release_edit(S, ROW.into(), number);
        // Its first try finds no actor.
        tokio::time::sleep(Duration::from_millis(100)).await;
        if moves {
            desk.moves().commit(S, &fenced, 1).await.unwrap();
            // The main Store says so as well, as at the end of `to_actor`.
            desk.hub.mark_session(S, SessionMark::Moved);
        }
        assert_eq!(desk.moves().settle(S).unwrap(), moves);
        desk.until_nothing_is_open().await;
        assert_eq!(desk.hub.is_actor_session(S), moves);
        desk.nothing_left();
        desk.end().await;
    }
}

/// Its time came while a client had it open, on either side.
#[tokio::test]
async fn an_open_draft_that_came_due_waits_for_its_editor_and_is_not_lost() {
    let mut desk = Desk::new(full()).await;
    let (tx, mut armed) = mpsc::channel(8);
    desk.hub.set_scheduler_tx(tx);
    let number = desk.edit("d2");
    desk.hub.fire_scheduled_draft(S, "d2");
    let drafts = |state: &State| state.drafts.len();

    desk.moves().to_actor(S).await.unwrap();
    // The late wake, as `an_overdue_timer_says_that_it_is_late` finds it.
    let due = Rule::DraftDue {
        id: "d2".into(),
        at_ms: Some(5),
    };
    desk.give(due, None).await.unwrap();
    let state = desk.state();
    assert_eq!((drafts(&state), state.deferred), (5, vec!["d2".to_owned()]));

    while armed.try_recv().is_ok() {}
    desk.moves().to_hub(S).await.unwrap();
    let armed = std::iter::from_fn(|| armed.try_recv().ok()).any(
        |timer| matches!(timer, ScheduleCmd::ArmDraft { draft_id, fire_at_ms: 5, .. } if draft_id == "d2"),
    );
    assert!(armed, "the Hub's timer finds it again");
    desk.hub.fire_scheduled_draft(S, "d2");
    let ids = |rows: Option<Vec<QueuedMessage>>| -> Vec<_> {
        rows.unwrap().into_iter().map(|row| row.id).collect()
    };
    assert!(ids(desk.main().await.drafts()).contains(&"d2".to_owned()));
    // The queue is paused, so it waits there after the release.
    assert!(desk.hub.release_queue_editing_if_epoch(S, "d2", number));
    let stored = desk.main().await;
    assert!(!ids(stored.drafts()).contains(&"d2".to_owned()));
    assert_eq!(stored.queue().unwrap().len(), 4);
    desk.nothing_left();
    desk.end().await;
}

/// The Controller started anew, and the session returns before the time is over in
/// which its editor may come back.
#[tokio::test]
async fn an_editor_from_before_a_restart_holds_no_row_after_the_return() {
    let mut desk = Desk::new(full()).await;
    desk.edit(ROW);
    desk.moves().to_actor(S).await.unwrap();
    let reports = Reports::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub.clone());
    reports.show_all().unwrap();
    assert_eq!(desk.open_row(), open());
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(desk.open_row(), open());
    desk.until_nothing_is_open().await;
    desk.nothing_left();
    desk.end().await;
}

/// The same, but somebody opens the row in the Hub before that time is over.
#[tokio::test]
async fn a_late_release_from_before_a_restart_leaves_a_newer_editor_alone() {
    let mut desk = Desk::new(full()).await;
    let old = desk.edit(ROW);
    desk.moves().to_actor(S).await.unwrap();
    let reports = Reports::new(Arc::clone(&desk.host), SCOPE.to_owned(), desk.hub.clone());
    reports.show_all().unwrap();
    desk.moves().to_hub(S).await.unwrap();
    let newer = desk.edit(ROW);
    assert!(newer > old);
    let late = crate::server::QUEUE_EDIT_RECONNECT_GRACE + Duration::from_secs(1);
    tokio::time::sleep(late).await;
    assert_eq!(desk.open_row(), open());
    // It is still the newer one's to close.
    assert!(desk.hub.release_queue_editing_if_epoch(S, ROW, newer));
    desk.nothing_left();
    desk.end().await;
}

/// The person goes on with the open draft, wherever the session is by then.
#[tokio::test]
async fn an_open_draft_is_saved_wherever_the_session_is() {
    let mut desk = Desk::new(full()).await;
    let caller = RequestCaller::Person;
    desk.edit("d3");
    let text = |stored: &StoredSession| {
        let drafts = stored.drafts().unwrap();
        drafts.into_iter().find(|row| row.id == "d3").unwrap().text
    };
    let before = text(&desk.main().await);

    // Nobody takes it while the session changes hands, and the client hears so.
    desk.moves().fence(S).await.unwrap();
    assert!(
        !desk
            .hub
            .edit_draft(S, "d3", "lost".into(), Vec::new(), &caller)
    );
    assert!(!desk.moves().settle(S).unwrap());
    assert_eq!(text(&desk.main().await), before);

    desk.moves().to_actor(S).await.unwrap();
    let edit = Rule::EditDraft {
        id: "d3".into(),
        text: Given::Given,
        by: Origin::Owner,
    };
    desk.give(edit, Some("from the actor")).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(text(&desk.main().await), "from the actor");
    assert_eq!(desk.open_row(), (json!("d3"), json!("tab")));
    assert!(
        desk.hub
            .edit_draft(S, "d3", "from the Hub".into(), Vec::new(), &caller)
    );
    desk.moves().to_actor(S).await.unwrap();
    desk.moves().to_hub(S).await.unwrap();
    assert_eq!(text(&desk.main().await), "from the Hub");
    desk.nothing_left();
    desk.end().await;
}

/// The head of a queue that is not paused waits for its editor.
#[tokio::test]
async fn an_open_head_does_not_leave_on_either_way() {
    let mut seed = full();
    let held = [
        keys::SESSION_QUEUE_PAUSED_PREFIX,
        keys::SESSION_RESOURCE_WAIT_PREFIX,
    ];
    seed.settings.retain(|(key, _)| !held.contains(key));
    seed.queue = vec![row("q5", Some("open"))];
    let mut desk = Desk::new(seed).await;
    desk.edit("q5");
    for _ in 0..2 {
        desk.moves().to_actor(S).await.unwrap();
        desk.give(Rule::Pause { on: false }, None).await.unwrap();
        assert_eq!(desk.state().queue.len(), 1);
        desk.moves().to_hub(S).await.unwrap();
        desk.hub.set_paused(S, false);
        assert_eq!(desk.main().await.queue().unwrap().len(), 1);
        desk.nothing_left();
    }
    desk.moves().to_actor(S).await.unwrap();
    let close = Rule::Edit {
        id: None,
        token: Some("tab".into()),
    };
    desk.give(close, None).await.unwrap();
    // Only now it leaves, and once.
    assert_eq!(desk.sent(), 1);
    desk.end().await;
}

/// Neither side sends a prompt by itself that the store could not record, and both know
/// why it stays.
#[tokio::test]
async fn a_prompt_that_was_not_recorded_waits_for_a_person_on_both_sides() {
    let mut seed = full();
    let changed = [
        keys::SESSION_QUEUE_PAUSED_PREFIX,
        keys::SESSION_RESOURCE_WAIT_PREFIX,
    ];
    seed.settings.retain(|(key, _)| !changed.contains(key));
    // Nobody has asked for it again yet.
    seed.queue[0].as_object_mut().unwrap().remove("explicit");
    let why = json!({"reason": NOT_STORED, "since_ms": 7, "for_person": ["head"]});
    seed.settings
        .push((keys::SESSION_RESOURCE_WAIT_PREFIX, why));
    let mut desk = Desk::new(seed).await;
    let before = desk.main().await;
    for _ in 0..2 {
        desk.moves().to_actor(S).await.unwrap();
        let state = desk.state();
        let back = state.returned_head().unwrap();
        assert_eq!(
            (back.passes, back.reason.as_deref()),
            (false, Some(NOT_STORED))
        );
        desk.moves().to_hub(S).await.unwrap();
        assert_eq!(desk.main().await, before);
        desk.nothing_left();
    }
    desk.end().await;
}
