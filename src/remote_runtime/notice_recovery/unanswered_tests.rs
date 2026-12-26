//! The stop of Matrix while a Machine still owes the answer for a notice.
use super::tests::seed_deferred_notice_fixture;
use super::{Left, recover_notices_of_connection, recover_unanswered_notices};
use crate::core::{
    HandoffOwner, Hub, PersistenceHealth, SessionMeta, StoreSink, StoreWrite, WorkOwner,
};
use crate::remote_runtime::{RemoteRuntime, prompt_tracking, tests::snapshot};
use crate::store::{
    DispatchClaim, NewPeerNotice, NoticeDeliveryState, PeerNoticeKind, Store,
    persisted_in_flight_key,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

const S: &str = "sess-parent";
const NOTICE: &str = "call-notice:call-1";

struct Start {
    hub: Hub,
    /// Of the acknowledged writes, how many the Store refuses.
    refuse: Arc<AtomicUsize>,
}

/// A process after another one that sent the notice under `command`.
fn start(hub: Hub, writes: crate::core::StoreReceiver, store: &Store, command: &str) -> Start {
    let refuse = Arc::new(AtomicUsize::new(0));
    let (acks, left, store) = (hub.store_ack_sink(), Arc::clone(&refuse), store.clone());
    let mut writes = writes;
    tokio::spawn(async move {
        while let Some(write) = writes.recv().await {
            match write {
                StoreWrite::UpdatePending {
                    session_id,
                    queue,
                    drafts,
                    settled_notices,
                    released_claims,
                    retired_dispatches,
                    ack_id: Some(id),
                    ..
                } => {
                    let refused = left
                        .try_update(Ordering::SeqCst, Ordering::SeqCst, |n| n.checked_sub(1))
                        .is_ok();
                    let stored = if refused {
                        Err("full".to_owned())
                    } else {
                        store
                            .update_pending_with_notice_ops(
                                &session_id,
                                &queue,
                                &drafts,
                                &settled_notices,
                                &released_claims,
                                &retired_dispatches,
                            )
                            .await
                            .map(|()| true)
                            .map_err(|error| error.to_string())
                    };
                    acks.complete(id, stored);
                }
                StoreWrite::MutateInFlightPrompts {
                    session_id,
                    mutation,
                } => {
                    (store.mutate_in_flight_prompts(&session_id, &mutation).await).unwrap();
                }
                _ => {}
            }
        }
    });
    hub.load_settings(vec![record(command)]);
    Start { hub, refuse }
}

fn record(command: &str) -> (String, serde_json::Value) {
    record_of(command, NOTICE)
}

fn record_of(command: &str, cmid: &str) -> (String, serde_json::Value) {
    let record = serde_json::json!({ "prompts": [{ "command_id": command, "prompt": {
        "session_id": S, "turn_id": "turn-1", "cmid": cmid, "dispatch_boot_id": "earlier",
        "content": [{ "type": "text", "text": "the whole notice" }],
    }}]});
    (persisted_in_flight_key(S), record)
}

async fn first(directory: &std::path::Path) -> (Start, Store) {
    let (sink, writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let store = seed_deferred_notice_fixture(directory, &hub).await;
    (start(hub, writes, &store, "cmd-1"), store)
}

fn gone(_: &SessionMeta) -> HandoffOwner {
    HandoffOwner::Gone
}

impl Start {
    async fn recover(
        &self,
        store: &Store,
        owner: impl Fn(&SessionMeta) -> HandoffOwner,
        shown: Result<bool, &'static str>,
    ) -> bool {
        let echoed =
            |_: String, _: String| async move { shown.map_err(|error| anyhow::anyhow!(error)) };
        recover_unanswered_notices(&self.hub, store, owner, echoed).await
    }

    /// The texts of the drafts. Nothing is queued, and no draft has a time.
    fn drafts(&self) -> Vec<String> {
        let (queue, drafts) = self.hub.queue_and_drafts(S, |_| true).unwrap();
        assert!(queue.is_empty());
        assert!(drafts.iter().all(|draft| draft.schedule.is_none()));
        drafts.into_iter().map(|draft| draft.text).collect()
    }

    fn record(&self) -> bool {
        !super::unanswered::records(&self.hub, S).is_empty()
    }
}

async fn state(store: &Store) -> (NoticeDeliveryState, Option<String>) {
    let row = store.call_notice_by_parent_completion_id(S, NOTICE).await;
    let row = row.unwrap().unwrap();
    (row.state, row.reason)
}

#[tokio::test]
async fn delivery_a1_x1_a_notice_without_an_answer_becomes_one_draft_after_a_restart() {
    let directory = tempfile::tempdir().unwrap();
    let (start_one, store) = first(directory.path()).await;
    assert!(start_one.recover(&store, gone, Ok(false)).await);
    assert_eq!(start_one.drafts(), ["the whole notice"]);
    let parked = (
        NoticeDeliveryState::Unknown,
        Some("execution_recovery_parked".to_owned()),
    );
    assert_eq!(state(&store).await, parked);
    assert!(!start_one.record());
    assert!(start_one.recover(&store, gone, Ok(false)).await);
    assert_eq!(start_one.drafts().len(), 1);

    // The process stopped before the record went: the row says what became of it.
    let (sink, writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let meta = start_one.hub.session_info(S).unwrap().meta;
    let origin = crate::model::SessionOrigin::Web;
    hub.create_local_session(
        S.into(),
        meta.provider,
        "/tmp".into(),
        "t".into(),
        origin,
        false,
    );
    let again = start(hub, writes, &store, "cmd-1");
    assert!(again.recover(&store, gone, Ok(false)).await);
    assert!(again.drafts().is_empty());
    assert!(!again.record());
}

#[tokio::test]
async fn delivery_a1_x1_nothing_is_decided_while_somebody_may_still_answer() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let before = state(&store).await;
    let unknown = |_: &SessionMeta| HandoffOwner::Unknown;
    assert!(!start.recover(&store, unknown, Ok(false)).await);
    let busy = |_: &SessionMeta| {
        let mut worker = snapshot(S);
        worker.state = crate::runtime_wire::WorkerState::Busy;
        worker.current_turn_id = Some("turn-1".into());
        HandoffOwner::Reported(Box::new(worker))
    };
    assert!(!start.recover(&store, busy, Ok(false)).await);
    // The transcript cannot be read.
    assert!(!start.recover(&store, gone, Err("closed")).await);
    // A worker is reported while the transcript is read.
    let asked = AtomicBool::new(false);
    let late = |_: &SessionMeta| {
        if asked.swap(true, Ordering::SeqCst) {
            HandoffOwner::Unknown
        } else {
            HandoffOwner::Gone
        }
    };
    assert!(!start.recover(&store, late, Ok(false)).await);
    assert!(start.drafts().is_empty());
    assert!(start.record());
    assert_eq!(state(&store).await, before);
}

#[tokio::test]
async fn delivery_a1_x1_a_refused_write_is_tried_on_the_next_round() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let before = state(&store).await;
    start.refuse.store(1, Ordering::SeqCst);
    assert!(!start.recover(&store, gone, Ok(false)).await);
    assert!(start.drafts().is_empty() && start.record());
    assert_eq!(state(&store).await, before);
    assert!(start.recover(&store, gone, Ok(false)).await);
    assert_eq!(start.drafts().len(), 1);
}

#[tokio::test]
async fn delivery_a1_x1_a_shown_notice_or_another_command_makes_no_draft() {
    for (command, shown) in [("cmd-1", true), ("cmd-0", false)] {
        let directory = tempfile::tempdir().unwrap();
        let (sink, writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
        let hub = Hub::with_store(Some(sink));
        let store = seed_deferred_notice_fixture(directory.path(), &hub).await;
        let start = start(hub, writes, &store, command);
        let before = state(&store).await;
        assert!(start.recover(&store, gone, Ok(shown)).await, "{command}");
        assert!(start.drafts().is_empty(), "{command}");
        assert!(!start.record(), "{command}");
        assert_eq!(state(&store).await, before, "{command}");
    }
}

/// These ends leave the text nowhere.
#[tokio::test]
async fn delivery_a1_x1_an_end_without_a_place_for_the_text_makes_one_draft() {
    for reason in [
        "dispatch_irrecoverable",
        "parent_unavailable",
        "undelivered_retired",
    ] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        store
            .mark_call_notice_unknown(S, NOTICE, reason, None, 2_500)
            .await
            .unwrap();
        for _ in 0..2 {
            assert!(start.recover(&store, gone, Ok(false)).await, "{reason}");
            assert_eq!(start.drafts(), ["the whole notice"], "{reason}");
            // As if the process had stopped before the record went.
            start.hub.load_settings(vec![record("cmd-1")]);
        }
    }
}

/// A finished command and a finished peer, whose notices an earlier process handed over.
async fn command_and_peer(store: &Store) -> [String; 2] {
    use crate::store::background_commands as commands;
    let new = commands::AdmitBackgroundCommand {
        command_id: "bg-1".into(),
        session_id: S.into(),
        owner_user_id: "system".into(),
        provider_account_id: String::new(),
        target_machine_id: "host-b".into(),
        operation_id: "operation-1".into(),
        args_hash: "digest".into(),
        expected_clear_generation: Some(0),
        command_preview: "fixture".into(),
        cwd: "/tmp".into(),
        deadline_ms: 2_000,
        now_ms: 1_000,
    };
    store.admit_background_command(new).await.unwrap();
    let end = commands::SettleBackgroundCommand {
        command_id: "bg-1".into(),
        state: commands::BackgroundCommandState::Completed,
        cleanup_state: commands::BackgroundCleanupState::Confirmed,
        exit_code: Some(0),
        reason: None,
        output_preview: None,
        output_total_bytes: 0,
        output_truncated: false,
        finished_at_ms: 1_100,
        now_ms: 1_100,
        enqueue_notice: true,
        notice_text: Some("the whole notice".into()),
    };
    let ended = store.settle_background_command(end).await.unwrap();
    assert!(ended.is_some());
    let peer = NewPeerNotice {
        completion_id: "session-notice:target:brief".into(),
        parent_session_id: S.into(),
        notice_kind: PeerNoticeKind::Single,
        membership_available: true,
        member_keys: vec!["member".into()],
        startup_failure_json: None,
        clear_generation: 0,
        notice_text: "the whole notice".into(),
        now_ms: 1_000,
    };
    let told = store.commit_peer_notice_and_retire_watches(&peer, &[], None);
    told.await.unwrap();
    let ids = [
        commands::completion_id_for_bg_command("bg-1"),
        peer.completion_id,
    ];
    for (id, command) in ids.iter().zip(["cmd-2", "cmd-3"]) {
        let claim = store
            .begin_call_notice_dispatch(S, id, command, 5_000)
            .await;
        assert!(matches!(claim.unwrap(), DispatchClaim::Claimed(_)));
    }
    ids
}

/// The notices that calls, commands and peers would tell again.
async fn open(store: &Store) -> [usize; 5] {
    let mut unconfirmed = 0;
    for kind in crate::agent_model::NoticeKind::ALL {
        let page = store.dispatch_unconfirmed_notices(kind, None, 10).await;
        unconfirmed += page.unwrap().len();
    }
    let commands = store.unsettled_background_command_notices_page(None, 10);
    [
        store
            .unsettled_call_notices_page(None, 10)
            .await
            .unwrap()
            .len(),
        commands.await.unwrap().len(),
        store
            .unsettled_peer_notices_page(None, 10)
            .await
            .unwrap()
            .len(),
        store.open_peer_notices().await.unwrap().len()
            + store.open_background_command_notices().await.unwrap().len(),
        unconfirmed,
    ]
}

/// Nothing that looks for open notices finds the end that a draft gives them.
#[tokio::test]
async fn delivery_a1_x1_no_source_tells_a_notice_with_a_draft_again() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let [command, peer] = command_and_peer(&store).await;
    assert_eq!(open(&store).await, [1, 1, 1, 2, 0]);
    let handed = [("cmd-1", NOTICE), ("cmd-2", &command), ("cmd-3", &peer)];
    for (command, cmid) in handed {
        start.hub.load_settings(vec![record_of(command, cmid)]);
        assert!(start.recover(&store, gone, Ok(false)).await, "{cmid}");
    }
    assert_eq!(start.drafts(), ["the whole notice"; 3]);
    assert_eq!(open(&store).await, [0; 5]);
    for (command, cmid) in handed {
        // And nobody can take it for a handover.
        let claim = store.begin_call_notice_dispatch(S, cmid, command, 6_000);
        assert!(!matches!(claim.await.unwrap(), DispatchClaim::Claimed(_)));
    }
}

/// The session moves between the look and the write.
#[tokio::test]
async fn delivery_a1_x1_a_session_that_goes_to_an_actor_gets_no_draft() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let before = state(&store).await;
    let looks = AtomicUsize::new(0);
    let moves = |_: &SessionMeta| {
        // The second look is the one under the commit lock.
        if looks.fetch_add(1, Ordering::SeqCst) == 1 {
            start.hub.show_actor(S, None);
        }
        HandoffOwner::Gone
    };
    assert!(!start.recover(&store, moves, Ok(false)).await);
    assert_eq!(looks.load(Ordering::SeqCst), 2);
    assert!(start.record());
    assert_eq!(state(&store).await, before);
}

/// While the draft is being stored, the session cannot go.
#[tokio::test]
async fn delivery_a1_x1_a_draft_that_is_being_stored_keeps_the_session() {
    let (sink, _writes) = StoreSink::channel(64, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let origin = crate::model::SessionOrigin::Web;
    let text = str::to_owned;
    hub.create_local_session(
        text(S),
        text("codex"),
        text("/tmp"),
        text("t"),
        origin,
        false,
    );
    let notice = (
        text("cmd-1"),
        text("the whole notice"),
        Vec::new(),
        text(NOTICE),
    );
    let _lock = hub.pending_commit_lock(S).await;
    let unsaved = || {
        let seen = hub.fence_for_actor(S).unwrap();
        // Nothing here has a transcript in the ledger, so it never goes.
        assert!(seen.reasons.contains(&"transcript"));
        seen.reasons.contains(&"unsaved_rows")
    };
    let before = unsaved();
    let stored = hub.preview_park_recovery_notices(S, std::slice::from_ref(&notice));
    let (mut preview, _stored) = stored.unwrap();
    assert!(unsaved());
    assert!(!hub.is_actor_session(S));
    hub.abort_park_recovery_notices(&mut preview);
    assert!(!before || unsaved());
}

/// The row says that it was not delivered, and it is back in the queue.
#[tokio::test]
async fn delivery_a1_x1_a_notice_that_waits_in_the_queue_gets_no_draft() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let end = store.mark_call_notice_unknown(S, NOTICE, "undelivered_retired", None, 2_500);
    assert!(end.await.unwrap());
    start.hub.set_paused(S, true);
    (start.hub).submit_call_notice(S, "call-1", "the whole notice".into());
    for _ in 0..2 {
        assert!(start.recover(&store, gone, Ok(false)).await);
        let (queue, drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
        assert_eq!((queue.len(), drafts.len()), (1, 0));
        assert_eq!(queue[0].cmid.as_deref(), Some(NOTICE));
        assert!(!start.record());
    }
}

/// Another notice with the same text is a draft, waits in the queue, or both.
#[tokio::test]
async fn delivery_a1_x1_the_same_text_of_another_notice_does_not_count() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let [_, peer] = command_and_peer(&store).await;
    assert!(start.recover(&store, gone, Ok(false)).await);
    assert_eq!(start.drafts(), ["the whole notice"]);
    start.hub.set_paused(S, true);
    (start.hub).submit_call_notice(S, "call-2", "the whole notice".into());
    for _ in 0..2 {
        start.hub.load_settings(vec![record_of("cmd-3", &peer)]);
        assert!(start.recover(&store, gone, Ok(false)).await);
        let (queue, drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
        assert_eq!(queue.len(), 1);
        let ids: Vec<_> = drafts.iter().map(|draft| draft.id.as_str()).collect();
        assert_eq!(ids, ["notice-cmd-1", "notice-cmd-3"]);
        assert!(!start.record());
    }
}

fn waits(left: Left) -> bool {
    matches!(left, Left::Waits(_))
}

/// A connection whose Machine has reported these workers.
fn connection(hub: &Hub, workers: Vec<crate::runtime_wire::WorkerSnapshot>) -> Arc<RemoteRuntime> {
    let runtime = RemoteRuntime::for_test(hub.clone(), workers);
    runtime.shared.connected.store(true, Ordering::Release);
    (runtime.shared.inventory_seen).store(true, Ordering::Release);
    runtime
}

impl Start {
    async fn round(&self, store: &Store, runtime: &RemoteRuntime) -> Left {
        let machine = self.hub.session_info(S).unwrap().meta.machine_id;
        let shown = |_: String, _: String| async { Ok(false) };
        recover_notices_of_connection(&self.hub, store, runtime, &machine, shown).await
    }
}

/// The admission of a command stands between its record and its place among the commands.
#[tokio::test]
async fn a_command_that_is_being_admitted_makes_no_draft() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let runtime = connection(&start.hub, Vec::new());
    let content = [serde_json::json!({ "type": "text", "text": "the whole notice" })];
    let prompt =
        prompt_tracking::prepare_sent_prompt(&start.hub, S, "turn-1", Some(NOTICE), &content);
    let admitted = prompt_tracking::admit_and_track_prompt(&runtime.shared, S, "cmd-1", prompt);
    admitted.unwrap();
    assert!(runtime.pending_for_test().is_empty());
    for _ in 0..3 {
        assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
        assert!(start.drafts().is_empty() && start.record());
    }
    // The next connection does not have it.
    let next = connection(&start.hub, Vec::new());
    assert_eq!(start.round(&store, &next).await, Left::Nothing);
    assert_eq!(start.drafts(), ["the whole notice"]);
}

/// Without its row in the ledger too, no notice is dropped, and every round ends.
#[tokio::test]
async fn a_full_round_leaves_the_rest_for_the_next() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let prompts: Vec<_> = (0..40)
        .map(|n| {
            let (_, one) = record_of(&format!("cmd-{n}"), &format!("call-notice:many-{n}"));
            one["prompts"][0].clone()
        })
        .collect();
    let all = serde_json::json!({ "prompts": prompts });
    start
        .hub
        .load_settings(vec![(persisted_in_flight_key(S), all)]);
    let runtime = connection(&start.hub, Vec::new());
    for (left, drafts) in [(Left::More, 16), (Left::More, 32), (Left::Nothing, 40)] {
        assert_eq!(start.round(&store, &runtime).await, left);
        assert_eq!(start.drafts().len(), drafts);
    }
    assert!(!start.record());
}

#[tokio::test]
async fn what_a_worker_has_not_repeated_yet_may_be_the_answer() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let mut worker = snapshot(S);
    worker.state = crate::runtime_wire::WorkerState::Running;
    worker.current_turn_id = None;
    worker.last_runtime_seq = 9;
    let runtime = connection(&start.hub, vec![worker.clone()]);
    for _ in 0..2 {
        assert!(waits(start.round(&store, &runtime).await));
        assert!(start.drafts().is_empty() && start.record());
    }
    // It was said once, not in every round.
    assert!(start.hub.has_waited(S, "cmd-1").is_some());
    let key = (S.to_owned(), worker.worker_epoch);
    runtime.shared.highwaters.lock().advance(key, 9);
    assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
    assert_eq!(start.drafts().len(), 1);
}

/// A session that moves to its actor is nobody's. The wait ends when the actor has it.
#[tokio::test]
async fn a_notice_waits_while_the_session_moves_to_its_actor() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let runtime = connection(&start.hub, Vec::new());
    // A draft would change it. Nobody can ask the Hub for the drafts of such a session.
    let before = state(&store).await;
    start.hub.await_birth(S, "its actor is not there yet");
    assert_eq!(start.hub.work_owner(S), WorkOwner::Nobody);
    for _ in 0..2 {
        assert!(waits(start.round(&store, &runtime).await));
        assert!(!start.recover(&store, gone, Ok(false)).await);
        assert_eq!(
            (state(&store).await, start.record()),
            (before.clone(), true)
        );
    }
    start.hub.mark_session(S, crate::core::SessionMark::Moved);
    start.hub.admit_left_out([S]);
    assert_eq!(start.hub.work_owner(S), WorkOwner::Actor);
    assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
    assert!(start.recover(&store, gone, Ok(false)).await);
    // What becomes of it is up to the actor.
    assert_eq!(
        (state(&store).await, start.record()),
        (before.clone(), true)
    );
}

/// An actor that gave the session back has put the text in its place before.
#[tokio::test]
async fn a_notice_that_an_actor_sent_gets_no_draft_in_a_session_of_the_hub() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let (key, mut stored) = record("cmd-1");
    stored["prompts"][0]["prompt"]["actor_attempt"] = "attempt".into();
    start.hub.load_settings(vec![(key, stored)]);
    let before = state(&store).await;
    assert!(!start.hub.is_actor_session(S));
    let runtime = connection(&start.hub, Vec::new());
    assert!(start.recover(&store, gone, Ok(false)).await);
    assert!(waits(start.round(&store, &runtime).await));
    assert!(start.drafts().is_empty() && start.record());
    assert_eq!(state(&store).await, before);
    // The log has it.
    assert!(start.hub.has_waited(S, "cmd-1").is_some());
}

/// A worker that gives a notice back without its command may mean any attempt.
#[tokio::test]
async fn delivery_a1_proof_a_return_without_a_command_is_for_a_person() {
    for (epoch, kept) in [("epoch-1", true), ("epoch-former", false)] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        let claim = store.record_call_notice_dispatch_worker_epoch(S, NOTICE, "cmd-1", "epoch-1");
        assert!(claim.await.unwrap());
        let before = state(&store).await;
        let rt = RemoteRuntime::for_test(start.hub.clone(), vec![snapshot(S)]);
        *rt.shared.native_store.lock() = Some(("local".into(), store.clone()));
        for _ in 0..2 {
            let returned = super::PendingUndeliveredNotice {
                session_id: S.into(),
                worker_epoch: epoch.into(),
                runtime_seq: 7,
                command_id: "unknown-command".into(),
                cmid: NOTICE.into(),
                text: "the whole notice".into(),
                content: vec![serde_json::json!({"type": "text", "text": "the whole notice"})],
                error: "not taken".into(),
                admitted: true,
            };
            let settled = super::settle_undelivered_notice(&rt.shared, Some(returned));
            settled.await.unwrap();
            let hub = &start.hub;
            hub.drain_teardown_requeues(std::time::Duration::from_secs(2))
                .await;
        }
        assert_eq!(start.drafts().len(), usize::from(kept), "{epoch}");
        assert_eq!(start.record(), !kept, "{epoch}");
        assert_eq!(state(&store).await == before, !kept, "{epoch}");
    }
}
