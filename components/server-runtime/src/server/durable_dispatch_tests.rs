//! A prompt the Controller accepted survives a crash before its durable
//! worker handoff, exactly once, whichever entry point accepted it.
use super::*;
use crate::core::{Delivery, DispatchReq, Hub, PersistenceHealth, PromptAdmission, StoreSink};
use crate::prompt_origin::RequestCaller;
use crate::scheduler::{WAKEUP_PREFIX, run_scheduler};
use std::time::Duration;

mod lost_handoffs;
mod stored_rows;
mod trash_timers;

const SESSION: &str = "durable-dispatch";
const PERSON: &RequestCaller = &RequestCaller::Person;

/// A Controller with an idle live session whose dispatcher never runs: every
/// accepted prompt stays in the window between acceptance and handoff.
struct Controller {
    hub: Hub,
    store: crate::store::Store,
    dispatches: tokio::sync::mpsc::Receiver<DispatchReq>,
    _stop: tokio::sync::watch::Sender<bool>,
    _artifacts: Arc<tempfile::TempDir>,
}

impl Controller {
    async fn start() -> Self {
        Self::start_with("codex").await
    }

    async fn start_with(provider: &str) -> Self {
        let root = Arc::new(tempfile::tempdir().unwrap());
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let mut meta = crate::store::fixtures::session(SESSION);
        meta.status = Status::Running;
        meta.provider = provider.to_owned();
        store.insert_session(&meta).await.unwrap();
        let this = Self::over(store, root);
        assert!(this.hub.project_persisted_session(meta));
        this
    }

    fn over(store: crate::store::Store, artifacts: Arc<tempfile::TempDir>) -> Self {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, writes) = StoreSink::channel(1024, health.clone());
        let hub = Hub::with_store(Some(sink));
        tokio::spawn(hub.show_stored_rows_only());
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            writes,
            health,
            shutdown,
            Some(hub.store_ack_sink()),
        ));
        let (dispatch_tx, dispatches) = tokio::sync::mpsc::channel(16);
        hub.set_dispatch_tx(dispatch_tx);
        let (scheduler, commands) = tokio::sync::mpsc::channel(256);
        hub.set_scheduler_tx(scheduler);
        tokio::spawn(run_scheduler(hub.clone(), commands));
        Self {
            hub,
            store,
            dispatches,
            _stop: stop,
            _artifacts: artifacts,
        }
    }

    async fn saved(&self) {
        let ack = self.hub.session_store_barrier(SESSION).unwrap();
        assert!(ack.await.unwrap().unwrap(), "earlier saves committed");
    }

    /// Stop here, and start a new Controller from what the Store holds.
    async fn crash(self) -> Self {
        self.saved().await;
        let next = Self::over(self.store.clone(), self._artifacts.clone());
        restore_hub_from_store(&next.store, &next.hub)
            .await
            .unwrap();
        for (session, at, prompt) in next.store.load_wakeups().await.unwrap() {
            next.hub.rearm_wakeup(&session, at, prompt);
        }
        next.hub.rearm_scheduled_drafts();
        next.stored().await;
        next
    }

    fn saving(&self) -> bool {
        let patch = self.hub.queue_resync(SESSION);
        let Some(crate::core::Outbound::SyncPatch { value, .. }) = patch else {
            panic!("the session is there");
        };
        value.get("saving").is_some()
    }

    /// Until the app may see every row of the Hub.
    async fn stored(&self) {
        for _ in 0..500 {
            if !self.saving() {
                return;
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        panic!("the rows are never stored");
    }

    fn rows(&self) -> Vec<String> {
        let (queue, drafts) = self.hub.queue_and_drafts(SESSION, |_| true).unwrap();
        queue.into_iter().chain(drafts).map(|m| m.text).collect()
    }

    async fn dispatched(&mut self) -> DispatchReq {
        tokio::time::timeout(Duration::from_secs(5), self.dispatches.recv())
            .await
            .expect("the idle session dispatches at once")
            .unwrap()
    }

    /// The durable worker handoff `send_pending` makes before transmission.
    async fn hand_off(&self, req: &DispatchReq) {
        let prompt = serde_json::json!({"text": req.text, "cmid": req.cmid});
        let ack = self
            .hub
            .admit_durable_in_flight_prompt(SESSION, "command", prompt)
            .unwrap()
            .unwrap();
        assert!(ack.await.unwrap().unwrap());
    }

    fn submit(&self, text: &str) {
        assert!(matches!(
            self.hub
                .submit(SESSION, text.into(), vec![], Some(text.into()), PERSON),
            PromptAdmission::Accepted { .. }
        ));
    }

    /// An overdue wakeup, as startup re-arms it.
    async fn overdue_wakeup(&self, fire_at_ms: i64) {
        self.store
            .upsert_wakeup(SESSION, fire_at_ms, "wake")
            .await
            .unwrap();
        self.hub.rearm_wakeup(SESSION, fire_at_ms, "wake".into());
    }
}

#[tokio::test]
async fn an_idle_submit_survives_a_crash_before_handoff() {
    let mut first = Controller::start().await;
    first.submit("normal");
    let _held = first.dispatched().await;
    assert!(first.rows().is_empty(), "no queued row is ever shown");
    assert_eq!(first.crash().await.rows(), ["normal"]);
}

#[tokio::test]
async fn an_idle_forced_submit_survives_a_crash_before_handoff() {
    let mut first = Controller::start().await;
    let admission = first.hub.force_submit_admission(
        SESSION,
        "forced".into(),
        vec![],
        Some("forced".into()),
        true,
        PERSON,
    );
    assert!(matches!(admission, PromptAdmission::Accepted { .. }));
    let _held = first.dispatched().await;
    assert!(first.rows().is_empty());
    assert_eq!(first.crash().await.rows(), ["forced"]);
}

#[tokio::test]
async fn an_idle_front_submit_survives_a_crash_before_handoff() {
    let mut first = Controller::start().await;
    first.hub.front_submit_with_outcome(
        SESSION,
        "front".into(),
        vec![],
        Some("front".into()),
        PERSON,
    );
    let _held = first.dispatched().await;
    assert!(first.rows().is_empty());
    assert_eq!(first.crash().await.rows(), ["front"]);
}

#[tokio::test]
async fn a_fired_scheduled_draft_survives_a_crash_before_handoff() {
    let mut first = Controller::start().await;
    first.hub.schedule_draft(
        SESSION,
        None,
        Some("draft-op".into()),
        "scheduled".into(),
        vec![],
        1,
        Delivery::Back,
        PERSON,
    );
    let _held = first.dispatched().await;
    assert!(first.rows().is_empty());
    let next = first.crash().await;
    assert_eq!(next.rows(), ["scheduled"]);
}

#[tokio::test]
async fn an_activated_draft_survives_a_crash_before_handoff() {
    let mut first = Controller::start().await;
    first
        .hub
        .add_draft(SESSION, "draft".into(), vec![], Some("d".into()), PERSON);
    first.stored().await;
    let id = first.hub.queue_and_drafts(SESSION, |_| true).unwrap().1[0]
        .id
        .clone();
    first
        .hub
        .activate_draft(SESSION, &id, Some("activate".into()), PERSON);
    let _held = first.dispatched().await;
    assert_eq!(first.crash().await.rows(), ["draft"]);
}

/// The queue row and the removal of the wakeup commit together, and a replay
/// of the same scheduled time finds the prompt it already produced.
#[tokio::test]
async fn a_fired_wakeup_survives_a_crash_before_handoff_and_replays_once() {
    let mut first = Controller::start().await;
    first.overdue_wakeup(1_000).await;
    let held = first.dispatched().await;
    assert_eq!(
        held.cmid.as_deref(),
        Some(format!("{WAKEUP_PREFIX}{SESSION}-1000").as_str()),
        "the id names the scheduled time, not the firing time"
    );
    let next = first.crash().await;
    assert_eq!(next.rows(), ["wake"]);
    assert!(next.store.load_wakeups().await.unwrap().is_empty());

    next.overdue_wakeup(1_000).await;
    for _ in 0..200 {
        next.saved().await;
        if next.store.load_wakeups().await.unwrap().is_empty() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
    }
    assert!(next.store.load_wakeups().await.unwrap().is_empty());
    assert_eq!(next.rows(), ["wake"], "the replay adds no second prompt");
}

/// Whatever already committed the handoff owns the prompt: its queue copy is
/// gone, so a restart never sends it again.
#[tokio::test]
async fn a_handed_off_prompt_is_not_restored_to_the_queue() {
    let mut first = Controller::start().await;
    first.submit("sent");
    let req = first.dispatched().await;
    first.hand_off(&req).await;
    let next = first.crash().await;
    assert!(next.rows().is_empty());
    let state = next.store.load_in_flight_prompt_state(SESSION).await;
    assert_eq!(state.unwrap().prompts.len(), 1);
}

/// Another queue change while the prompt is in the window keeps its copy.
#[tokio::test]
async fn queue_changes_in_the_window_keep_the_accepted_prompt() {
    let mut first = Controller::start().await;
    first.submit("accepted");
    let _held = first.dispatched().await;
    first.submit("behind");
    first.submit("withdrawn");
    let _ = first.hub.withdraw_queued_by_cmid(SESSION, "withdrawn");
    first.stored().await;
    let row = first.hub.queue_and_drafts(SESSION, |_| true).unwrap().0[0]
        .id
        .clone();
    let edit = crate::core::OwnerNoticeWithdrawalOp::EditQueued {
        id: &row,
        text: "edited",
        content: &[],
        by: &crate::prompt_origin::DeliveryOrigin::Owner,
    };
    assert!(matches!(
        first
            .hub
            .apply_or_preview_owner_notice_withdrawal(SESSION, &edit),
        crate::core::OwnerQueueMutation::AppliedSync(true)
    ));
    assert_eq!(first.crash().await.rows(), ["accepted", "edited"]);
}

/// An account gate returns the prompt to the queue: one row, not two.
#[tokio::test]
async fn a_dispatch_returned_to_the_queue_leaves_one_row() {
    let mut first = Controller::start().await;
    first.submit("gated");
    let req = first.dispatched().await;
    first.hub.set_paused(SESSION, true);
    first.hub.requeue_prompt(
        SESSION,
        req.text.clone(),
        req.content.clone(),
        req.cmid.clone(),
        req.origin.clone(),
        req.initiator.clone(),
    );
    first.stored().await;
    assert_eq!(first.rows(), ["gated"]);
    assert_eq!(first.crash().await.rows(), ["gated"]);
}

use crate::core::{PROMPT_CANCEL_UNCERTAIN as UNCERTAIN, PROMPT_CANCELLED as CANCELLED};

impl Controller {
    fn cancel(&self, cmid: &str) {
        let op = crate::core::OwnerNoticeWithdrawalOp::CancelSubmitted { cmid };
        assert!(matches!(
            self.hub
                .apply_or_preview_owner_notice_withdrawal(SESSION, &op),
            crate::core::OwnerQueueMutation::AppliedSync(false)
        ));
    }

    /// What the client was told about its cancels, as the transcript keeps it.
    fn told(&self) -> Vec<String> {
        let (events, _) = self.hub.snapshot(SESSION).unwrap();
        let kinds = events.into_iter().filter_map(|row| match row.event {
            Event::Update { update } => update["sessionUpdate"].as_str().map(str::to_owned),
            _ => None,
        });
        kinds
            .filter(|kind| [CANCELLED, UNCERTAIN].contains(&kind.as_str()))
            .collect()
    }
}

/// The cancel came while the prompt was with the dispatcher; the Controller
/// stopped before the prompt came back. It is not queued again.
#[tokio::test]
async fn a_crash_between_a_cancel_and_the_return_drops_the_prompt() {
    let mut first = Controller::start_with("claude-code").await;
    first.submit("cancelled");
    let _held = first.dispatched().await;
    first.submit("behind");
    first.cancel("cancelled");
    let mut next = first.crash().await;
    assert_eq!(next.rows(), ["behind"]);
    assert_eq!(next.told(), [CANCELLED]);
    assert!(
        next.dispatches.try_recv().is_err(),
        "a restore sends nothing"
    );
    // Settled for good: another restart finds nothing to report.
    let key = format!(
        "{}{SESSION}",
        crate::core::settings_keys::SESSION_CANCELLED_PROMPTS_PREFIX
    );
    let last = next.crash().await;
    assert_eq!(last.rows(), ["behind"]);
    assert!(last.hub.setting(&key).is_none_or(|value| value.is_null()));
}

/// The prompt was handed to the Machine: it may have run, so a restart neither
/// sends it nor answers its cancel. The answer comes once, when the prompt's
/// fate is known, and no later restart repeats it.
#[tokio::test]
async fn a_cancel_after_the_handoff_is_answered_once_its_fate_is_known() {
    for (fate, answer) in [
        ("returned", vec![CANCELLED]),
        ("draft", vec![UNCERTAIN]),
        ("echo", vec![]),
    ] {
        let mut first = Controller::start_with("claude-code").await;
        first.submit("cancelled");
        let req = first.dispatched().await;
        first.hand_off(&req).await;
        first.cancel("cancelled");
        let mut next = first.crash().await;
        for restart in 0..2 {
            assert!(
                next.rows().is_empty() && next.told().is_empty(),
                "{restart}"
            );
            next = next.crash().await;
        }
        let cmid = Some("cancelled".to_owned());
        match fate {
            "returned" => assert!(next.hub.settle_cancelled_return(SESSION, "cancelled")),
            "draft" => next
                .hub
                .park_recovery_draft(SESSION, req.text.clone(), vec![], cmid),
            _ => {
                let update = serde_json::json!({
                    "sessionUpdate": "user_message_chunk",
                    "content": {"type": "text", "text": "cancelled"},
                });
                next.hub
                    .push_tagged(SESSION, Event::Update { update }, cmid);
            }
        }
        for restart in 0..2 {
            next.stored().await;
            assert_eq!(next.told(), answer, "{fate} {restart}");
            let (queue, drafts) = next.hub.queue_and_drafts(SESSION, |_| true).unwrap();
            assert_eq!(
                (queue.len(), drafts.len()),
                (0, usize::from(fate == "draft"))
            );
            assert!(!next.hub.settle_cancelled_return(SESSION, "cancelled"));
            next = next.crash().await;
        }
        assert!(next.dispatches.try_recv().is_err(), "nothing is sent again");
    }
}

/// A crash can leave both the queue copy and the handoff record of one prompt.
/// Its cancel gets exactly one answer, "uncertain", and nothing is sent again.
#[tokio::test]
async fn a_cancelled_prompt_stored_twice_is_only_uncertain() {
    let mut first = Controller::start_with("claude-code").await;
    first.submit("cancelled");
    let req = first.dispatched().await;
    let (queue, drafts) = first.hub.durable_pending_snapshot(SESSION).unwrap();
    first.hand_off(&req).await;
    first.cancel("cancelled");
    first.saved().await;
    let store = &first.store;
    store
        .update_pending(SESSION, &queue, &drafts)
        .await
        .unwrap();
    let stored = store.load_all().await.unwrap().remove(0).queue;
    let record = store.load_in_flight_prompt_state(SESSION).await.unwrap();
    assert_eq!((stored.len(), record.prompts.len()), (1, 1));

    let mut next = first.crash().await;
    for restart in 0..2 {
        assert_eq!(next.told(), [UNCERTAIN], "restart {restart}");
        let (queue, drafts) = next.hub.queue_and_drafts(SESSION, |_| true).unwrap();
        assert!(queue.is_empty());
        assert_eq!(drafts.len(), 1, "only a person can send it");
        // A late word of the worker adds no second answer.
        assert!(!next.hub.settle_cancelled_return(SESSION, "cancelled"));
        next.hub.set_status(SESSION, Status::Exited, None);
        next.hub.set_status(SESSION, Status::Running, None);
        next.hub.retry_resource_wait(SESSION);
        assert!(next.dispatches.try_recv().is_err());
        next = next.crash().await;
    }
}

/// Owner rule for provider accounts: a prompt that may have reached a Claude
/// session is never sent again by a restart, while one that provably never
/// left the Controller is dispatched once, by the ordinary gated drain.
#[tokio::test]
async fn a_restart_never_resends_a_claude_prompt_that_may_have_been_sent() {
    // The handoff committed; whether the worker sent it is unknown.
    let mut first = Controller::start_with("claude-code").await;
    first.submit("uncertain");
    let req = first.dispatched().await;
    first.hand_off(&req).await;
    let mut next = first.crash().await;
    next.hub.set_status(SESSION, Status::Exited, None);
    next.hub.set_status(SESSION, Status::Running, None);
    next.hub.retry_resource_wait(SESSION);
    assert!(next.dispatches.try_recv().is_err(), "nothing is sent again");
    assert!(next.rows().is_empty());

    // The handoff never committed: nothing can have reached the provider.
    let mut first = Controller::start_with("claude-code").await;
    first.submit("unsent");
    let _held = first.dispatched().await;
    let mut next = first.crash().await;
    assert!(
        next.dispatches.try_recv().is_err(),
        "a restore itself sends nothing"
    );
    next.hub.set_status(SESSION, Status::Exited, None);
    next.hub.set_status(SESSION, Status::Running, None);
    let again = next.dispatched().await;
    assert_eq!(again.cmid.as_deref(), Some("unsent"));
    assert!(!again.explicit, "it gains no bypass of Pause or holds");
    assert!(next.dispatches.try_recv().is_err(), "and only once");
}

/// A queue commit that overlaps the handoff may store the copy beside the
/// in-flight record. Transmission waits until that is ruled out, and a crash
/// in between leaves a draft only a person can send.
#[tokio::test]
async fn a_claude_handoff_during_another_queue_commit_is_not_sent_again() {
    let mut first = Controller::start_with("claude-code").await;
    first
        .hub
        .add_draft(SESSION, "parked".into(), vec![], Some("p".into()), PERSON);
    first.stored().await;
    let draft = first.hub.queue_and_drafts(SESSION, |_| true).unwrap().1[0]
        .id
        .clone();
    first.submit("sent");
    let req = first.dispatched().await;
    let overlapping = first
        .hub
        .stage_atomic_draft_removal(SESSION, &draft)
        .unwrap();
    let prompt = serde_json::json!({"text": req.text, "cmid": req.cmid});
    let mut sendable = first
        .hub
        .admit_durable_in_flight_prompt(SESSION, "command", prompt)
        .unwrap()
        .unwrap();
    first.saved().await;
    let stored = first.store.load_all().await.unwrap().remove(0).queue;
    assert_eq!(stored.len(), 1, "the overlap left the copy stored");
    assert!(
        tokio::time::timeout(Duration::from_millis(100), &mut sendable)
            .await
            .is_err(),
        "so the prompt may not be transmitted yet"
    );
    let mut next = Controller::over(first.store.clone(), first._artifacts.clone());
    restore_hub_from_store(&next.store, &next.hub)
        .await
        .unwrap();
    next.hub.set_status(SESSION, Status::Exited, None);
    next.hub.set_status(SESSION, Status::Running, None);
    next.hub.activate_all_drafts(SESSION, PERSON);
    let (queue, drafts) = next.hub.queue_and_drafts(SESSION, |_| true).unwrap();
    assert!(queue.is_empty());
    assert!(
        drafts
            .iter()
            .any(|row| row.text == "sent" && row.id.starts_with("recovery-"))
    );
    while let Ok(sent) = next.dispatches.try_recv() {
        assert_ne!(sent.text, "sent");
    }

    // The first Controller, had it lived: the copy goes, then the prompt may.
    drop(overlapping);
    assert!(sendable.await.unwrap().unwrap());
    let stored = first.store.load_all().await.unwrap().remove(0).queue;
    assert!(
        stored.iter().all(|row| row.text != "sent"),
        "no copy is stored once it may be sent"
    );
}

/// The record of a prompt and the queue without it are one transaction. When it
/// fails at either write, neither is there.
#[tokio::test]
async fn a_handoff_stores_its_record_and_the_queue_together_or_neither() {
    for broken in [
        None,
        Some("UPDATE OF queue ON sessions"),
        Some("INSERT ON settings WHEN NEW.key LIKE '%in_flight%'"),
    ] {
        let mut first = Controller::start().await;
        let parked = Some("parked".to_owned());
        (first.hub).add_draft(SESSION, "parked".into(), vec![], parked, PERSON);
        first.submit("sent");
        first.submit("next");
        let req = first.dispatched().await;
        first.stored().await;
        let texts = async |store: &crate::store::Store| {
            let row = store.load_all().await.unwrap().remove(0);
            [row.queue, row.drafts].map(|rows| rows.into_iter().map(|m| m.text).collect::<Vec<_>>())
        };
        let before = texts(&first.store).await;
        assert_eq!(before, [vec!["sent", "next"], vec!["parked"]]);
        if let Some(at) = broken {
            let trigger =
                format!("CREATE TRIGGER no BEFORE {at} BEGIN SELECT RAISE(ABORT,'broken'); END");
            first.store.execute_for_test(&trigger).await.unwrap();
        }
        let prompt = serde_json::json!({"text": req.text, "cmid": req.cmid});
        let ack = (first.hub)
            .admit_durable_in_flight_prompt(SESSION, "command", prompt)
            .unwrap()
            .unwrap();
        let sendable = matches!(ack.await, Ok(Ok(true)));
        assert_eq!(sendable, broken.is_none(), "{broken:?}");
        let state = first.store.load_in_flight_prompt_state(SESSION).await;
        let recorded = !state.unwrap().prompts.is_empty();
        assert_eq!(recorded, broken.is_none(), "{broken:?}");
        let after = texts(&first.store).await;
        if broken.is_none() {
            assert_eq!(after, [vec!["next"], vec!["parked"]]);
        } else {
            assert_eq!(after, before, "{broken:?}");
        }
    }
}

/// Notice transactions write a queue snapshot of their own under the commit
/// lock; a handoff they overlap waits for them and removes what they stored.
#[tokio::test]
async fn a_handoff_waits_for_a_queue_snapshot_taken_before_it() {
    let mut first = Controller::start_with("claude-code").await;
    first.submit("sent");
    let req = first.dispatched().await;
    let lock = first.hub.pending_commit_lock(SESSION).await;
    let (queue, drafts) = first.hub.durable_pending_snapshot(SESSION).unwrap();
    assert_eq!(queue.len(), 1);
    let prompt = serde_json::json!({"text": req.text, "cmid": req.cmid});
    let sendable = first
        .hub
        .admit_durable_in_flight_prompt(SESSION, "command", prompt)
        .unwrap()
        .unwrap();
    first.saved().await;
    first
        .store
        .update_pending(SESSION, &queue, &drafts)
        .await
        .unwrap();
    drop(lock);
    assert!(sendable.await.unwrap().unwrap());
    let stored = first.store.load_all().await.unwrap().remove(0).queue;
    assert!(stored.is_empty(), "the stale snapshot was replaced first");
}

/// A completion notice returns from its own delivery ledger.
#[tokio::test]
async fn a_completion_notice_keeps_no_queue_copy() {
    let mut first = Controller::start().await;
    first.hub.submit_call_notice(SESSION, "call", "done".into());
    let _held = first.dispatched().await;
    assert!(first.crash().await.rows().is_empty());
}

/// The parent's call ledger owns a managed prompt and submits it again after a
/// restart, so no second copy may wait in the child's queue.
#[tokio::test]
async fn a_managed_prompt_keeps_no_queue_copy() {
    let mut first = Controller::start().await;
    assert!(
        first
            .hub
            .submit_managed_prompt(SESSION, "call", "managed".into())
            .admitted()
    );
    let _held = first.dispatched().await;
    assert!(first.crash().await.rows().is_empty());
}

/// A stale timer fires nothing and leaves the newer wakeup's record alone.
#[tokio::test]
async fn a_stale_wakeup_generation_neither_fires_nor_deletes() {
    let mut first = Controller::start().await;
    let later = chrono::Utc::now().timestamp_millis() + 600_000;
    first
        .store
        .upsert_wakeup(SESSION, later, "new")
        .await
        .unwrap();
    first.hub.rearm_wakeup(SESSION, later, "new".into());
    let current = first.hub.wakeup_generation(SESSION).unwrap();
    assert!(!first.hub.fire_wakeup(SESSION, current + 1, "old".into()));
    first.saved().await;
    assert!(first.dispatches.try_recv().is_err());
    assert_eq!(first.store.load_wakeups().await.unwrap().len(), 1);
}

/// Deleting the fired wakeup never touches one scheduled for another time.
#[tokio::test]
async fn consuming_a_wakeup_leaves_a_newer_one() {
    let first = Controller::start().await;
    first
        .store
        .upsert_wakeup(SESSION, 2_000, "new")
        .await
        .unwrap();
    for (due, left) in [(1_000, 1), (2_000, 0)] {
        first
            .store
            .update_pending_consuming_wakeup(SESSION, &[], &[], &[], &[], &[], Some(due))
            .await
            .unwrap();
        assert_eq!(first.store.load_wakeups().await.unwrap().len(), left);
    }
}

/// The API's 202 follows the commit: the row is in the Store when it arrives,
/// and a save that never commits is reported as unproven.
#[tokio::test]
async fn an_accepted_answer_follows_the_store_commit() {
    let mut fixture = peer_notices::tests::document_fixture().await;
    let meta = fixture.add(SESSION, "codex", false).await;
    let (_stop, _writer) = peer_notices::tests::attach_store_hub(&mut fixture);
    let state = fixture.state.clone();
    let (dispatch_tx, mut dispatches) = tokio::sync::mpsc::channel(4);
    state.hub.set_dispatch_tx(dispatch_tx);
    state.hub.set_status(SESSION, Status::Running, None);
    let auth = AuthenticatedProductRequest {
        principal: ProductPrincipal {
            user_id: meta.owner_user_id.unwrap(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        caller: RequestCaller::Person,
        cookie_session: None,
        device_identity: None,
        permissions: None,
    };
    let request = serde_json::json!({"text": "keep", "operation": "api-op"});
    let response = session_api::api_session_prompt(
        State(state.clone()),
        Extension(auth),
        Path(SESSION.into()),
        Json(serde_json::from_value(request).unwrap()),
    )
    .await;
    assert_eq!(response.status(), StatusCode::ACCEPTED);
    let store = state.store.as_ref().unwrap();
    let stored = store.load_all().await.unwrap();
    let row = stored.iter().find(|s| s.meta.id == SESSION).unwrap();
    assert_eq!(row.queue[0].cmid.as_deref(), Some("api-op"));
    assert!(
        dispatches.try_recv().is_ok(),
        "it was dispatched, not queued"
    );

    // Nothing drains this Hub's writes, so its save cannot be confirmed.
    let (sink, _unread) = StoreSink::channel(16, Arc::new(PersistenceHealth::default()));
    let stuck = Hub::with_store(Some(sink));
    let mut meta = crate::store::fixtures::session(SESSION);
    meta.status = Status::Running;
    assert!(stuck.project_persisted_session(meta));
    let _ = stuck.submit(SESSION, "keep".into(), vec![], Some("op".into()), PERSON);
    assert!(
        !stuck
            .pending_saved(SESSION, Duration::from_millis(50))
            .await
    );
}

/// A save the full write queue refused is written again before the answer.
#[tokio::test]
async fn a_refused_save_is_written_again() {
    let root = tempfile::tempdir().unwrap();
    let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let mut meta = crate::store::fixtures::session(SESSION);
    meta.status = Status::Running;
    store.insert_session(&meta).await.unwrap();
    let health = Arc::new(PersistenceHealth::default());
    let (sink, writes) = StoreSink::channel(1, health.clone());
    let hub = Hub::with_store(Some(sink));
    assert!(hub.project_persisted_session(meta));
    let (dispatch_tx, _dispatches) = tokio::sync::mpsc::channel(4);
    hub.set_dispatch_tx(dispatch_tx);
    // Fill the one-slot write queue before the prompt arrives.
    let _barrier = hub.session_store_barrier("other");
    assert!(
        hub.submit(SESSION, "keep".into(), vec![], Some("op".into()), PERSON)
            .admitted()
    );
    let (_stop, shutdown) = tokio::sync::watch::channel(false);
    tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
        store.clone(),
        writes,
        health,
        shutdown,
        Some(hub.store_ack_sink()),
    ));
    assert!(hub.pending_saved(SESSION, Duration::from_secs(5)).await);
    let stored = store.load_all().await.unwrap().remove(0).queue;
    assert_eq!(stored[0].text, "keep");
}
