use std::sync::Arc;
use std::time::Duration;

use tokio::sync::{broadcast, mpsc};

use super::super::{
    CommandOutcome, DispatchReq, FanoutFrame, Hub, Outbound, OwnerNoticeWithdrawalOp,
    OwnerQueueMutation, PersistenceHealth, PromptAdmission, QueuedMessage, SessionOrigin, Status,
    StoreReceiver, StoreSink, StoreWrite,
};
use super::{EDIT_NOT_STORED, NOT_STORED, SaveTicket};
use crate::prompt_origin::RequestCaller;

const SESSION: &str = "stored-queue";
const PERSON: &RequestCaller = &RequestCaller::Person;

/// A Hub whose Store is the test: it says what becomes of each save.
struct Scene {
    hub: Hub,
    writes: StoreReceiver,
    dispatches: mpsc::Receiver<DispatchReq>,
    live: broadcast::Receiver<Arc<FanoutFrame>>,
    /// Prompts that the worker has.
    sent: Vec<DispatchReq>,
}

struct Save {
    /// The rows and the copy of a prompt that is leaving.
    queue: Vec<String>,
    ticket: SaveTicket,
}

#[derive(Debug, PartialEq)]
struct Shown {
    queue: Vec<String>,
    saving: bool,
    confirmed: Vec<String>,
}

fn texts(rows: &[QueuedMessage]) -> Vec<String> {
    rows.iter().map(|row| row.text.clone()).collect()
}

fn shown(frame: &Outbound) -> Option<Shown> {
    let Outbound::SyncPatch {
        state,
        value,
        confirmed,
        ..
    } = frame
    else {
        return None;
    };
    state.starts_with("queue:").then(|| Shown {
        queue: texts(&serde_json::from_value::<Vec<_>>(value["queue"].clone()).unwrap()),
        saving: value.get("saving").is_some(),
        confirmed: confirmed.clone(),
    })
}

fn show(queue: &[&str], saving: bool, confirmed: &[&str]) -> Shown {
    let owned = |all: &[&str]| all.iter().map(|one| (*one).to_owned()).collect();
    Shown {
        queue: owned(queue),
        saving,
        confirmed: owned(confirmed),
    }
}

impl Scene {
    fn idle() -> Self {
        let (sink, writes) = StoreSink::channel(256, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        let (dispatch, dispatches) = mpsc::channel(16);
        hub.set_dispatch_tx(dispatch);
        hub.create_local_session(
            SESSION.into(),
            "codex".into(),
            "/tmp".into(),
            SESSION.into(),
            SessionOrigin::Web,
            false,
        );
        hub.set_status(SESSION, Status::Running, None);
        tokio::spawn(hub.show_stored_rows_only());
        let live = hub.subscribe();
        Self {
            hub,
            writes,
            dispatches,
            live,
            sent: Vec::new(),
        }
    }

    /// With a prompt at the worker, so that others queue.
    async fn busy() -> Self {
        let mut scene = Self::idle();
        assert!(scene.submit("running"));
        scene.save().await.ticket.stored();
        scene.dispatched().await;
        // The worker has it, so no save has a copy of it any more.
        {
            let mut sessions = scene.hub.inner.sessions.lock();
            sessions.get_mut(SESSION).unwrap().durable_handoff_head = None;
        }
        scene.news().await;
        scene
    }

    fn submit(&self, text: &str) -> bool {
        let id = Some(text.to_owned());
        let admission = self.hub.submit(SESSION, text.into(), vec![], id, PERSON);
        assert_ne!(admission, PromptAdmission::Rejected);
        admission != PromptAdmission::Duplicate
    }

    async fn save(&mut self) -> Save {
        loop {
            let write = tokio::time::timeout(Duration::from_secs(5), self.writes.recv());
            if let StoreWrite::UpdatePending {
                queue,
                ticket: Some(ticket),
                ..
            } = write.await.expect("a save").unwrap()
            {
                let queue = texts(&queue);
                return Save { queue, ticket };
            }
        }
    }

    /// What the clients heard of the queue, and which messages were refused.
    async fn heard(&mut self) -> (Vec<Shown>, Vec<String>) {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let (mut news, mut refused) = (Vec::new(), Vec::new());
        while let Ok(frame) = self.live.try_recv() {
            if let Outbound::CommandResult {
                cmid,
                outcome,
                message,
                ..
            } = frame.outbound()
            {
                assert_eq!(*outcome, CommandOutcome::Rejected);
                assert_eq!(message, NOT_STORED);
                refused.push(cmid.clone());
            }
            news.extend(shown(frame.outbound()));
        }
        (news, refused)
    }

    /// What was refused, with the reason that the person reads.
    async fn refusals(&mut self) -> Vec<(String, String)> {
        tokio::time::sleep(Duration::from_millis(30)).await;
        let mut refused = Vec::new();
        while let Ok(frame) = self.live.try_recv() {
            if let Outbound::CommandResult { cmid, message, .. } = frame.outbound() {
                refused.push((cmid.clone(), message.clone()));
            }
        }
        refused
    }

    async fn news(&mut self) -> Vec<Shown> {
        let (news, refused) = self.heard().await;
        assert!(refused.is_empty(), "nobody refused {refused:?}");
        news
    }

    /// What a client that connects now is told.
    fn resync(&self) -> Shown {
        shown(&self.hub.queue_resync(SESSION).unwrap()).unwrap()
    }

    async fn dispatched(&mut self) -> String {
        let req = tokio::time::timeout(Duration::from_secs(5), self.dispatches.recv());
        let req = req.await.expect("the prompt leaves").unwrap();
        let text = req.text.clone();
        self.sent.push(req);
        text
    }

    async fn nothing_leaves(&mut self) {
        tokio::time::sleep(Duration::from_millis(30)).await;
        assert!(self.dispatches.try_recv().is_err(), "a prompt left");
    }

    fn row(&self, text: &str) -> String {
        let sessions = self.hub.inner.sessions.lock();
        let row = sessions[SESSION].queue.iter().find(|row| row.text == text);
        row.unwrap().id.clone()
    }
}

#[tokio::test]
async fn a_message_shows_as_queued_when_it_is_stored() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    let save = scene.save().await;
    assert_eq!(save.queue, ["b"]);
    assert_eq!(scene.news().await, []);
    assert_eq!(scene.resync(), show(&[], true, &[]));
    let (queue, _) = scene.hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert!(queue.is_empty(), "nobody else is told either");

    save.ticket.stored();
    assert_eq!(scene.news().await, [show(&["b"], false, &["b"])]);
    assert_eq!(scene.resync(), show(&["b"], false, &["b"]));
}

#[tokio::test]
async fn messages_sent_quickly_keep_their_order() {
    let mut scene = Scene::busy().await;
    for text in ["b", "c", "d"] {
        scene.submit(text);
    }
    let first = scene.save().await;
    let (_second, third) = (scene.save().await, scene.save().await);
    assert_eq!(third.queue, ["b", "c", "d"]);
    first.ticket.stored();
    assert_eq!(scene.news().await, [show(&["b"], true, &["b"])]);
    // The last save has all rows.
    third.ticket.stored();
    let all = ["b", "c", "d"];
    assert_eq!(scene.news().await, [show(&all, false, &all)]);
}

#[tokio::test]
async fn no_prompt_leaves_before_it_is_stored() {
    type Send = fn(&Hub);
    let ways: [Send; 4] = [
        |hub| {
            hub.submit(SESSION, "p".into(), vec![], Some("p".into()), PERSON);
        },
        |hub| {
            hub.front_submit_with_outcome(SESSION, "p".into(), vec![], Some("p".into()), PERSON);
        },
        |hub| {
            hub.force_submit_admission(SESSION, "p".into(), vec![], Some("p".into()), true, PERSON);
        },
        |hub| {
            hub.submit_context(SESSION, "p".into(), vec![], "p".into(), PERSON);
        },
    ];
    for (n, send) in ways.into_iter().enumerate() {
        let mut scene = Scene::idle();
        send(&scene.hub);
        let mut save = scene.save().await;
        scene.nothing_leaves().await;
        while let Ok(StoreWrite::UpdatePending { ticket, .. }) = scene.writes.try_recv() {
            save.ticket = ticket.unwrap();
        }
        save.ticket.stored();
        assert_eq!(scene.dispatched().await, "p", "way {n}");
        scene.nothing_leaves().await;
    }
}

#[tokio::test]
async fn an_unknown_result_is_no_failure_and_the_rows_are_saved_again() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    drop(scene.save().await);
    let again = scene.save().await;
    assert_eq!(again.queue, ["b"]);
    assert_eq!(scene.news().await, []);
    assert!(scene.resync().saving);
    // An attempt without an answer, and then the Store refuses it.
    again.ticket.unclear();
    again.ticket.refused("no");
    let third = scene.save().await;
    assert_eq!(third.queue, ["b"]);
    assert_eq!(scene.news().await, []);
    third.ticket.stored();
    assert_eq!(scene.news().await, [show(&["b"], false, &["b"])]);
}

#[tokio::test]
async fn a_prompt_with_an_unknown_result_leaves_once_when_it_is_stored() {
    let mut scene = Scene::idle();
    scene.submit("p");
    drop(scene.save().await);
    let again = scene.save().await;
    scene.nothing_leaves().await;
    again.ticket.stored();
    assert_eq!(scene.dispatched().await, "p");
    scene.nothing_leaves().await;
}

#[tokio::test]
async fn a_refused_message_leaves_the_queue_and_is_told_as_unsent() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    scene.save().await.ticket.stored();
    scene.news().await;
    scene.submit("c");
    scene.save().await.ticket.refused("no");
    let without = scene.save().await;
    assert_eq!(without.queue, ["b"], "a restart does not bring it back");
    without.ticket.stored();
    let (news, refused) = scene.heard().await;
    assert_eq!(refused, ["c"]);
    assert!(news.iter().all(|one| one.queue == ["b"]), "{news:?}");

    // Only the person sends it again, with the same ID.
    assert!(scene.submit("c"));
    scene.save().await.ticket.stored();
    assert_eq!(scene.news().await, [show(&["b", "c"], false, &["b", "c"])]);
}

#[tokio::test]
async fn a_refused_prompt_never_leaves() {
    let mut scene = Scene::idle();
    scene.submit("p");
    scene.save().await.ticket.refused("no");
    assert_eq!(scene.heard().await.1, ["p"]);
    let without = scene.save().await;
    assert!(without.queue.is_empty());
    without.ticket.stored();
    scene.nothing_leaves().await;

    // The session is free for the next one.
    assert!(scene.submit("p"));
    scene.save().await.ticket.stored();
    assert_eq!(scene.dispatched().await, "p");
}

/// The first save may be in the Store: a restart would bring the message back
/// until a later save without it is stored.
#[tokio::test]
async fn a_message_is_not_told_as_unsent_while_a_restart_could_send_it() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    drop(scene.save().await);
    scene.save().await.ticket.refused("no");
    let without = scene.save().await;
    assert!(without.queue.is_empty());
    assert_eq!(scene.heard().await.1, [""; 0]);
    assert!(scene.resync().saving);
    without.ticket.stored();
    assert_eq!(scene.heard().await.1, ["b"]);

    // The same if a later save with the message is still on its way.
    scene.submit("c");
    scene.submit("d");
    let (first, second) = (scene.save().await, scene.save().await);
    first.ticket.refused("no");
    let without = scene.save().await;
    assert_eq!(without.queue, ["d"]);
    assert_eq!(scene.heard().await.1, [""; 0]);
    second.ticket.stored();
    assert_eq!(scene.heard().await.1, [""; 0]);
    without.ticket.stored();
    assert_eq!(scene.heard().await.1, ["c"]);
}

#[tokio::test]
async fn the_same_id_again_gets_the_state_of_the_first() {
    let mut scene = Scene::busy().await;
    // On its way to the Store.
    assert!(scene.submit("b"));
    let save = scene.save().await;
    assert!(!scene.submit("b"));
    assert_eq!(scene.news().await, [], "not stored, so no receipt");
    save.ticket.stored();
    assert_eq!(scene.news().await, [show(&["b"], false, &["b"])]);
    // Queued.
    assert!(!scene.submit("b"));
    assert_eq!(scene.news().await, [show(&["b"], false, &["b"])]);
    // Removed.
    assert!(scene.hub.remove_queued(SESSION, &scene.row("b")));
    scene.save().await.ticket.stored();
    scene.news().await;
    assert!(!scene.submit("b"));
    assert_eq!(scene.news().await, [show(&[], false, &["b"])]);
    // At the worker: no second prompt.
    assert!(!scene.submit("running"));
    scene.nothing_leaves().await;
}

#[tokio::test]
async fn edits_and_removals_show_when_they_are_stored() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    scene.save().await.ticket.stored();
    scene.news().await;

    let id = scene.row("b");
    let image = serde_json::json!({"type": "image", "data": "YWJj", "mimeType": "image/png"});
    let content = vec![image.clone()];
    let hub = scene.hub.clone();
    assert!(hub.edit_queued(SESSION, &id, "b2".into(), content, PERSON));
    let save = scene.save().await;
    assert_eq!(save.queue, ["b2"]);
    assert_eq!(scene.resync(), show(&["b"], true, &["b"]));
    assert!(scene.news().await.iter().all(|one| one.queue == ["b"]));
    save.ticket.stored();
    assert_eq!(scene.news().await.last().unwrap().queue, ["b2"]);
    let (queue, _) = hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert_eq!(queue[0].content, [image], "with its attachment");

    assert!(hub.remove_queued(SESSION, &id));
    let save = scene.save().await;
    assert_eq!(scene.resync(), show(&["b2"], true, &["b"]));
    save.ticket.stored();
    assert_eq!(*scene.news().await.last().unwrap(), show(&[], false, &[]));
}

/// The message stays as it is stored, and the person who edited it is told.
#[tokio::test]
async fn a_refused_edit_is_told_and_the_message_stays() {
    let mut scene = Scene::busy().await;
    scene.submit("b");
    scene.save().await.ticket.stored();
    scene.news().await;
    let id = scene.row("b");
    let hub = scene.hub.clone();
    let edit = |text: &str, cmid: Option<&str>| {
        hub.expect_edit(SESSION, &id, text, &[], cmid);
        assert!(hub.edit_queued(SESSION, &id, text.into(), vec![], PERSON));
    };
    edit("b2", Some("edit-1"));
    scene.save().await.ticket.refused("no");
    let before = scene.save().await;
    assert_eq!(before.queue, ["b"]);
    before.ticket.stored();
    let refused = scene.refusals().await;
    assert_eq!(refused, [("edit-1".to_owned(), EDIT_NOT_STORED.to_owned())]);
    assert_eq!(scene.resync(), show(&["b"], false, &["b"]));

    // The same edit once more, by hand. A restart could still bring the first
    // save of it back, so the refusal is told when a later save is stored.
    edit("b2", Some("edit-1"));
    drop(scene.save().await);
    scene.save().await.ticket.refused("no");
    let before = scene.save().await;
    assert!(scene.refusals().await.is_empty());
    before.ticket.stored();
    assert_eq!(scene.refusals().await.len(), 1);

    // An edit that is stored is not refused later on.
    edit("b3", Some("edit-2"));
    scene.save().await.ticket.stored();
    assert_eq!(scene.news().await.last().unwrap().queue, ["b3"]);
    edit("b4", None);
    scene.save().await.ticket.refused("no");
    scene.save().await.ticket.stored();
    assert!(scene.refusals().await.is_empty());
    assert_eq!(scene.resync().queue, ["b3"]);
}

/// The web app removes, clears and cancels through this path.
#[tokio::test]
async fn a_message_that_the_app_removed_is_not_queued_again() {
    type Op = fn(&str) -> OwnerNoticeWithdrawalOp<'_>;
    let ops: [Op; 3] = [
        |id| OwnerNoticeWithdrawalOp::RemoveQueued { id },
        |_| OwnerNoticeWithdrawalOp::ClearQueue,
        |_| OwnerNoticeWithdrawalOp::CancelSubmitted { cmid: "b" },
    ];
    for op in ops {
        let mut scene = Scene::busy().await;
        scene.submit("b");
        scene.save().await.ticket.stored();
        let id = scene.row("b");
        let done = scene
            .hub
            .apply_or_preview_owner_notice_withdrawal(SESSION, &op(&id));
        assert!(matches!(done, OwnerQueueMutation::AppliedSync(true)));
        scene.save().await.ticket.stored();
        scene.news().await;
        assert!(!scene.submit("b"));
        assert_eq!(scene.news().await, [show(&[], false, &["b"])]);
    }
}

#[path = "draft_move_tests.rs"]
mod draft_move;
