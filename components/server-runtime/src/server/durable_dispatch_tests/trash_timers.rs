//! What a session's timers do when they fall due while it is in the Trash:
//! nothing is sent, then or later, and a person finds a plain draft.
use super::*;
use crate::session_folders::FolderActor;

const DELAY_MS: i64 = 300;

fn soon() -> i64 {
    chrono::Utc::now().timestamp_millis() + DELAY_MS
}

async fn until_due() {
    tokio::time::sleep(Duration::from_millis(DELAY_MS.unsigned_abs() + 200)).await;
}

impl Controller {
    fn trash(&self) {
        self.hub
            .trash_items(&FolderActor::local(), &[], &[SESSION.into()], 1)
            .unwrap();
    }

    fn untrash(&self) {
        self.hub
            .restore_items(&FolderActor::local(), &[], &[SESSION.into()])
            .unwrap();
    }

    fn schedule(&self, at: i64) {
        self.hub.schedule_draft(
            SESSION,
            None,
            Some("draft-op".into()),
            "scheduled".into(),
            vec![],
            at,
            Delivery::Back,
            PERSON,
        );
    }

    async fn wakeup(&self, at: i64) {
        self.store.upsert_wakeup(SESSION, at, "wake").await.unwrap();
        self.hub.rearm_wakeup(SESSION, at, "wake".into());
    }

    /// Both prompts are plain drafts, nothing was or will be sent.
    async fn assert_kept_unsent(&mut self) {
        let sent = tokio::time::timeout(Duration::from_millis(300), self.dispatches.recv()).await;
        assert!(sent.is_err(), "nothing is sent unasked");
        self.saved().await;
        let (queue, drafts) = self.hub.queue_and_drafts(SESSION, |_| true).unwrap();
        assert!(queue.is_empty(), "nothing waits to be sent");
        let mut texts: Vec<_> = drafts.iter().map(|draft| draft.text.as_str()).collect();
        texts.sort_unstable();
        assert_eq!(texts, ["scheduled", "wake"]);
        assert!(drafts.iter().all(|draft| draft.schedule.is_none()));
        let wakeup = drafts.iter().find(|draft| draft.text == "wake").unwrap();
        let origin = wakeup.origin.as_ref();
        assert!(origin.is_some_and(|origin| !origin.is_owner()));
        assert!(self.store.load_wakeups().await.unwrap().is_empty());
    }

    async fn notices(&self) -> usize {
        self.saved().await;
        let events = self.store.durable_session_events_after(SESSION, -1, 1_000);
        let events = events.await.unwrap();
        let events = serde_json::to_string(&events).unwrap();
        events
            .matches("while this session was in the Trash")
            .count()
    }
}

async fn trashed_with_timers() -> Controller {
    let first = Controller::start().await;
    let at = soon();
    first.schedule(at);
    first.wakeup(at).await;
    first.trash();
    first
}

#[tokio::test]
async fn timers_due_in_the_trash_stay_unsent_through_restore_and_restart() {
    let mut first = trashed_with_timers().await;
    until_due().await;
    first.assert_kept_unsent().await;
    first.untrash();
    first.assert_kept_unsent().await;
    let mut next = first.crash().await;
    next.assert_kept_unsent().await;
    assert!(next.notices().await >= 1, "the timeline says why");
}

/// The Controller was down when they fell due, and the session still in the
/// Trash when it came back.
#[tokio::test]
async fn timers_due_while_down_in_the_trash_stay_unsent() {
    let first = trashed_with_timers().await;
    first.saved().await;
    let store = first.store.clone();
    let artifacts = first._artifacts.clone();
    drop(first);
    until_due().await;
    let mut next = Controller::over(store, artifacts).crash().await;
    next.assert_kept_unsent().await;
    next.untrash();
    next.assert_kept_unsent().await;
    next.crash().await.assert_kept_unsent().await;
}

/// No scheduler ran, so only the restore can settle them; a crash right after
/// it finds them settled.
#[tokio::test]
async fn a_restore_settles_what_no_timer_did() {
    let first = Controller::start().await;
    let (scheduler, _commands) = tokio::sync::mpsc::channel(256);
    first.hub.set_scheduler_tx(scheduler);
    let at = soon();
    first.schedule(at);
    first.wakeup(at).await;
    first.trash();
    until_due().await;
    first.untrash();
    assert_eq!(first.notices().await, 1);
    first.crash().await.assert_kept_unsent().await;
}

#[tokio::test]
async fn timers_still_ahead_at_restore_keep_their_time() {
    let mut first = Controller::start().await;
    let at = chrono::Utc::now().timestamp_millis() + 1_000;
    first.schedule(at);
    first.wakeup(at).await;
    first.trash();
    first.untrash();
    assert_eq!(first.notices().await, 0);
    let mut sent = vec![first.dispatched().await.text];
    assert!(chrono::Utc::now().timestamp_millis() >= at);
    tokio::time::sleep(Duration::from_millis(200)).await;
    sent.extend(first.rows());
    sent.sort_unstable();
    assert_eq!(sent, ["scheduled", "wake"]);
}

/// The wakeup's record committed before the Trash did, and its answer came
/// after.
#[tokio::test]
async fn a_wakeup_confirmed_in_the_trash_is_settled_at_restore() {
    let mut first = Controller::start().await;
    let at = soon();
    first.schedule(at);
    first
        .store
        .upsert_wakeup(SESSION, at, "wake")
        .await
        .unwrap();
    first.trash();
    let armed = first
        .hub
        .arm_wakeup_if_current(SESSION, 1, at, "wake".into());
    assert!(!armed);
    until_due().await;
    first.untrash();
    first.assert_kept_unsent().await;
    first.crash().await.assert_kept_unsent().await;
}

/// The wakeup came due while the move was being saved, and the move failed:
/// the session never was in the Trash, so its wakeup still runs, once.
#[tokio::test]
async fn a_wakeup_due_during_a_move_that_fails_still_runs_once() {
    let mut first = Controller::start().await;
    first.wakeup(soon()).await;
    let moving = first
        .hub
        .reserve_trash_items(&FolderActor::local(), &[], &[SESSION.into()], 1)
        .unwrap();
    until_due().await;
    assert!(first.dispatches.try_recv().is_err(), "held during the move");
    drop(moving);
    assert_eq!(first.dispatched().await.text, "wake");
    first.saved().await;
    assert!(first.store.load_wakeups().await.unwrap().is_empty());
    let again = tokio::time::timeout(Duration::from_millis(300), first.dispatches.recv()).await;
    assert!(again.is_err());
}

/// The same, but the move succeeds: the wakeup was not queued meanwhile, so
/// the restore finds nothing to send.
#[tokio::test]
async fn timers_due_during_a_move_stay_unsent_after_the_restore() {
    let mut first = Controller::start().await;
    let at = soon();
    first.schedule(at);
    first.wakeup(at).await;
    let moving = first
        .hub
        .reserve_trash_items(&FolderActor::local(), &[], &[SESSION.into()], 1)
        .unwrap();
    until_due().await;
    first.hub.commit_reserved_trash(moving, false);
    first.untrash();
    first.assert_kept_unsent().await;
    first.crash().await.assert_kept_unsent().await;
}

/// The wakeup and the scheduled draft came due before the move and wait in the queue,
/// as does the message of another session. The restore keeps all of them as drafts.
/// What a person sent stays where it was.
#[tokio::test]
async fn automatic_prompts_queued_before_the_trash_stay_unsent_after_the_restore() {
    let first = Controller::start().await;
    first.hub.set_paused(SESSION, true);
    let at = soon();
    first.schedule(at);
    first.wakeup(at).await;
    until_due().await;
    let peer = RequestCaller::Agent {
        session_id: "other".into(),
    };
    for (text, caller) in [("peer", &peer), ("typed", PERSON)] {
        let id = Some(format!("{text}-op"));
        let sent = first.hub.submit(SESSION, text.into(), vec![], id, caller);
        assert!(matches!(sent, PromptAdmission::Accepted { .. }), "{text}");
    }
    let waits = |controller: &Controller| {
        let (queue, drafts) = controller.hub.queue_and_drafts(SESSION, |_| true).unwrap();
        [queue, drafts].map(|rows| {
            let mut rows: Vec<_> = rows.into_iter().map(|row| row.text).collect();
            rows.sort_unstable();
            rows
        })
    };
    first.saved().await;
    first.stored().await;
    assert_eq!(waits(&first)[0], ["peer", "scheduled", "typed", "wake"]);
    first.trash();
    first.untrash();
    first.saved().await;
    first.stored().await;
    let kept = [vec!["typed"], vec!["peer", "scheduled", "wake"]];
    assert_eq!(waits(&first), kept);
    let progress = first.hub.prompt_progress(SESSION, "peer-op");
    assert_eq!(progress, crate::core::PromptProgress::Drafted);
    let mut next = first.crash().await;
    assert_eq!(waits(&next), kept);
    next.hub.set_paused(SESSION, false);
    next.hub.set_status(SESSION, Status::Running, None);
    assert_eq!(next.dispatched().await.text, "typed");
    let again = tokio::time::timeout(Duration::from_millis(300), next.dispatches.recv()).await;
    assert!(again.is_err(), "nothing is sent unasked");
}

/// The Hub's own save before the restore was lost. The restore itself settles the
/// queue in the Store, so a start finds nothing to send.
#[tokio::test]
async fn the_store_settles_the_queue_in_the_transaction_of_the_restore() {
    let first = Controller::start().await;
    first.hub.set_paused(SESSION, true);
    first.wakeup(soon()).await;
    until_due().await;
    first.trash();
    first.saved().await;
    let one = [SESSION.to_owned()];
    first.store.set_sessions_trashed(&one, None).await.unwrap();
    let next = Controller::over(first.store.clone(), first._artifacts.clone());
    let mut next = next.crash().await;
    let (queue, drafts) = next.hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert!(queue.is_empty());
    assert_eq!((drafts.len(), drafts[0].text.as_str()), (1, "wake"));
    next.hub.set_paused(SESSION, false);
    let sent = tokio::time::timeout(Duration::from_millis(300), next.dispatches.recv()).await;
    assert!(sent.is_err(), "nothing is sent unasked");
}
