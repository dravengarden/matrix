//! The stop of Matrix while a Machine still owes the answer for a notice.
use super::tests::seed_deferred_notice_fixture;
use super::unanswered::{LOOKS, TRIES};
use super::{Left, Look, recover_notices_of_connection};
use crate::core::{Hub, PersistenceHealth, StoreSink, StoreWrite, WorkOwner};
use crate::remote_runtime::{RemoteRuntime, prompt_tracking, tests::snapshot};
use crate::store::{
    DispatchClaim, NewPeerNotice, NoticeDeliveryState, PeerNoticeKind, Store,
    persisted_in_flight_key,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::Duration;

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
    // Room for the writes of thousands of sessions that a test creates at once.
    let (sink, writes) = StoreSink::channel(32_768, Arc::new(PersistenceHealth::default()));
    let hub = Hub::with_store(Some(sink));
    let store = seed_deferred_notice_fixture(directory, &hub).await;
    (start(hub, writes, &store, "cmd-1"), store)
}

impl Start {
    /// The first round of a new connection whose Machine has no worker. Whether nothing is
    /// left.
    async fn recover(&self, store: &Store, shown: Result<bool, &'static str>) -> bool {
        let runtime = connection(&self.hub, Vec::new());
        self.ask(store, &runtime, &mut Look::default(), shown).await == Left::Nothing
    }

    async fn ask(
        &self,
        store: &Store,
        runtime: &RemoteRuntime,
        look: &mut Look,
        shown: Result<bool, &'static str>,
    ) -> Left {
        let machine = self.hub.session_info(S).unwrap().meta.machine_id;
        let shown = |_: String, _: String| async move {
            shown.map(Some).map_err(|error| anyhow::anyhow!(error))
        };
        recover_notices_of_connection(&self.hub, store, runtime, &machine, look, shown).await
    }

    /// The texts of the drafts. Nothing is queued, and no draft has a time.
    fn drafts(&self) -> Vec<String> {
        let (queue, drafts) = self.hub.queue_and_drafts(S, |_| true).unwrap();
        assert!(queue.is_empty());
        assert!(drafts.iter().all(|draft| draft.schedule.is_none()));
        drafts.into_iter().map(|draft| draft.text).collect()
    }

    fn record(&self) -> bool {
        let machine = self.hub.session_info(S).unwrap().meta.machine_id;
        !self.hub.handoffs_on(S, &machine).is_empty()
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
    assert!(start_one.recover(&store, Ok(false)).await);
    assert_eq!(start_one.drafts(), ["the whole notice"]);
    let parked = (
        NoticeDeliveryState::Unknown,
        Some("execution_recovery_parked".to_owned()),
    );
    assert_eq!(state(&store).await, parked);
    assert!(!start_one.record());
    assert!(start_one.recover(&store, Ok(false)).await);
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
    assert!(again.recover(&store, Ok(false)).await);
    assert!(again.drafts().is_empty());
    assert!(!again.record());
}

#[tokio::test]
async fn delivery_a1_x1_nothing_is_decided_while_somebody_may_still_answer() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let before = state(&store).await;
    // The Machine is away, or has not told yet which workers it has.
    let runtime = connection(&start.hub, Vec::new());
    runtime.shared.connected.store(false, Ordering::Release);
    assert!(waits(start.round(&store, &runtime).await));
    let runtime = connection(&start.hub, Vec::new());
    (runtime.shared.inventory_seen).store(false, Ordering::Release);
    assert!(waits(start.round(&store, &runtime).await));
    let mut worker = snapshot(S);
    worker.state = crate::runtime_wire::WorkerState::Busy;
    worker.current_turn_id = Some("turn-1".into());
    let runtime = connection(&start.hub, vec![worker]);
    assert!(waits(start.round(&store, &runtime).await));
    // The transcript cannot be read, or does not say it clearly.
    assert!(!start.recover(&store, Err("closed")).await);
    let runtime = connection(&start.hub, Vec::new());
    let machine = start.hub.session_info(S).unwrap().meta.machine_id;
    let (hub, look) = (&start.hub, &mut Look::default());
    let unclear = |_: String, _: String| async { Ok(None) };
    let left = recover_notices_of_connection(hub, &store, &runtime, &machine, look, unclear);
    assert!(waits(left.await));
    // The connection ends while the transcript is read.
    let ends = |_: String, _: String| {
        runtime.shared.connected.store(false, Ordering::Release);
        async { Ok(Some(false)) }
    };
    let look = &mut Look::default();
    let left = recover_notices_of_connection(hub, &store, &runtime, &machine, look, ends);
    assert!(waits(left.await));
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
    assert!(!start.recover(&store, Ok(false)).await);
    assert!(start.drafts().is_empty() && start.record());
    assert_eq!(state(&store).await, before);
    assert!(start.recover(&store, Ok(false)).await);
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
        assert!(start.recover(&store, Ok(shown)).await, "{command}");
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
            assert!(start.recover(&store, Ok(false)).await, "{reason}");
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
        assert!(start.recover(&store, Ok(false)).await, "{cmid}");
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
    let runtime = connection(&start.hub, Vec::new());
    let machine = start.hub.session_info(S).unwrap().meta.machine_id;
    let (hub, look) = (&start.hub, &mut Look::default());
    let moves = |_: String, _: String| {
        hub.show_actor(S, None);
        async { Ok(Some(false)) }
    };
    let left = recover_notices_of_connection(hub, &store, &runtime, &machine, look, moves);
    assert!(waits(left.await));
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
        assert!(start.recover(&store, Ok(false)).await);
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
    assert!(start.recover(&store, Ok(false)).await);
    assert_eq!(start.drafts(), ["the whole notice"]);
    start.hub.set_paused(S, true);
    (start.hub).submit_call_notice(S, "call-2", "the whole notice".into());
    for _ in 0..2 {
        start.hub.load_settings(vec![record_of("cmd-3", &peer)]);
        assert!(start.recover(&store, Ok(false)).await);
        let (queue, drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
        assert_eq!(queue.len(), 1);
        let ids: Vec<_> = drafts.iter().map(|draft| draft.id.as_str()).collect();
        assert_eq!(ids, ["recovery-notice-cmd-1", "recovery-notice-cmd-3"]);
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
        (self.ask(store, runtime, &mut Look::default(), Ok(false))).await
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
    let mut look = Look::default();
    for (left, drafts) in [(Left::More, 16), (Left::More, 32), (Left::Nothing, 40)] {
        assert_eq!(
            start.ask(&store, &runtime, &mut look, Ok(false)).await,
            left
        );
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
    let why = "its worker repeats what it did";
    assert!(start.hub.has_waited(S, "cmd-1", why).1);
    let key = (S.to_owned(), worker.worker_epoch);
    runtime.shared.highwaters.lock().advance(key, 9);
    assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
    assert_eq!(start.drafts().len(), 1);
}

/// An idle worker after a restart of Matrix: nobody knows what was acknowledged before.
fn idle_worker() -> crate::runtime_wire::WorkerSnapshot {
    let mut worker = snapshot(S);
    worker.state = crate::runtime_wire::WorkerState::Running;
    worker.current_turn_id = None;
    worker.last_runtime_seq = 9;
    worker
}

const ALMOST: Duration = Duration::from_secs(50);

#[tokio::test]
async fn an_idle_worker_that_stays_quiet_has_repeated_everything() {
    for shown in [false, true] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        let runtime = connection(&start.hub, vec![idle_worker()]);
        let ask = async || {
            let mut look = Look::default();
            start.ask(&store, &runtime, &mut look, Ok(shown)).await
        };
        assert!(waits(ask().await));
        runtime.age_quiet_workers(ALMOST);
        assert!(waits(ask().await));
        // It says something, and may go on.
        let event = crate::runtime_wire::Frame::WorkerEvent {
            agent_no: None,
            session_id: S.into(),
            worker_epoch: idle_worker().worker_epoch,
            runtime_seq: 3,
            event: crate::runtime_wire::RuntimeEvent::Update {
                update: serde_json::json!({ "sessionUpdate": "usage_update" }),
                cmid: None,
            },
            diagnostics: Vec::new(),
        };
        crate::remote_runtime::inventory::defer_worker_event(&runtime.shared, event).unwrap();
        assert!(waits(ask().await));
        runtime.age_quiet_workers(ALMOST);
        assert!(waits(ask().await));
        assert!(start.drafts().is_empty() && start.record());
        runtime.age_quiet_workers(ALMOST);
        assert_eq!(ask().await, Left::Nothing);
        assert_eq!(start.drafts().len(), usize::from(!shown));
        assert!(!start.record() && runtime.pending_for_test().is_empty());
    }
}

/// Whatever keeps it from being idle can be the notice, however long it is silent.
#[tokio::test]
async fn a_worker_that_is_not_idle_is_waited_for_without_a_limit() {
    use crate::runtime_wire::WorkerState;
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let (mut runs, mut queued) = (idle_worker(), idle_worker());
    runs.state = WorkerState::Busy;
    runs.current_turn_id = Some("turn-1".into());
    queued.pending_prompt_count = 1;
    let mut workers = vec![runs, queued];
    for state in [
        WorkerState::Busy,
        WorkerState::Starting,
        WorkerState::Draining,
    ] {
        let mut worker = idle_worker();
        worker.state = state;
        workers.push(worker);
    }
    for worker in workers {
        let runtime = connection(&start.hub, vec![worker.clone()]);
        for _ in 0..3 {
            assert!(waits(start.round(&store, &runtime).await), "{worker:?}");
            runtime.age_quiet_workers(10 * ALMOST);
        }
        assert!(start.drafts().is_empty() && start.record(), "{worker:?}");
    }
}

/// Time that passes while nobody can know anything does not count.
#[tokio::test]
async fn the_time_of_an_idle_worker_needs_an_unbroken_connection() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let runtime = connection(&start.hub, vec![idle_worker()]);
    let shared = &runtime.shared;
    for missing in [&shared.connected, &shared.inventory_seen] {
        assert!(waits(start.round(&store, &runtime).await));
        missing.store(false, Ordering::Release);
        for _ in 0..3 {
            runtime.age_quiet_workers(10 * ALMOST);
            assert!(waits(start.round(&store, &runtime).await));
        }
        missing.store(true, Ordering::Release);
        assert!(waits(start.round(&store, &runtime).await));
        runtime.age_quiet_workers(ALMOST);
        assert!(waits(start.round(&store, &runtime).await));
        // Nobody asked in between.
        shared.interrupted_reloads.disconnected();
        assert!(waits(start.round(&store, &runtime).await));
        runtime.age_quiet_workers(ALMOST);
        assert!(waits(start.round(&store, &runtime).await));
    }
    assert!(start.drafts().is_empty() && start.record());
    runtime.age_quiet_workers(ALMOST);
    assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
    assert_eq!(start.drafts().len(), 1);
}

/// Output that Matrix has not taken yet can be the answer.
#[tokio::test]
async fn missing_output_of_an_idle_worker_is_waited_for_without_a_limit() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let runtime = connection(&start.hub, vec![idle_worker()]);
    assert!(waits(start.round(&store, &runtime).await));
    start.hub.keep_output_in_ledger(S);
    start.hub.hold_output(S, "its rows cannot be stored");
    assert!(start.hub.misses_output(S));
    for _ in 0..3 {
        runtime.age_quiet_workers(10 * ALMOST);
        assert!(waits(start.round(&store, &runtime).await));
    }
    assert!(start.record());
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
        assert_eq!(
            (state(&store).await, start.record()),
            (before.clone(), true)
        );
    }
    start.hub.mark_session(S, crate::core::SessionMark::Moved);
    start.hub.admit_left_out([S]);
    assert_eq!(start.hub.work_owner(S), WorkOwner::Actor);
    assert_eq!(start.round(&store, &runtime).await, Left::Nothing);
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
    assert!(waits(start.round(&store, &runtime).await));
    assert!(start.drafts().is_empty() && start.record());
    assert_eq!(state(&store).await, before);
    // The log has it.
    assert!(start.hub.has_waited(S, "cmd-1", "").0.is_some());
}

/// Sixteen whose rows cannot be read fill the tries of a round, and the last one is not
/// among them.
#[tokio::test]
async fn notices_that_keep_failing_leave_the_others_their_turn() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let ids: Vec<_> = (0..=TRIES)
        .map(|n| format!("call-notice:many-{n:02}"))
        .collect();
    let prompts: Vec<_> = (ids.iter().enumerate())
        .map(|(n, id)| record_of(&format!("cmd-{n}"), id).1["prompts"][0].clone())
        .collect();
    let all = serde_json::json!({ "prompts": prompts });
    (start.hub).load_settings(vec![(persisted_in_flight_key(S), all)]);
    let runtime = connection(&start.hub, Vec::new());
    let machine = start.hub.session_info(S).unwrap().meta.machine_id;
    let asked = AtomicUsize::new(0);
    let shown = |_: String, id: String| {
        asked.fetch_add(1, Ordering::SeqCst);
        let last = id == ids[TRIES];
        async move {
            if last {
                Ok(Some(false))
            } else {
                Err(anyhow::anyhow!("closed"))
            }
        }
    };
    let (hub, mut look) = (&start.hub, Look::default());
    let mut round = async || {
        recover_notices_of_connection(hub, &store, &runtime, &machine, &mut look, shown).await
    };
    assert_eq!(round().await, Left::More);
    assert!(start.drafts().is_empty());
    assert!(waits(round().await));
    assert_eq!(start.drafts(), ["the whole notice"]);
    // Until one is due, nobody asks the Store again.
    assert_eq!(asked.load(Ordering::SeqCst), TRIES + 1);
    assert!(waits(round().await));
    assert_eq!(asked.load(Ordering::SeqCst), TRIES + 1);
    tokio::time::pause();
    tokio::time::advance(std::time::Duration::from_secs(61)).await;
    tokio::time::resume();
    round().await;
    assert_eq!(asked.load(Ordering::SeqCst), 2 * TRIES + 1);
    assert!(start.record());
}

/// Neither the sessions without a record nor the records of others make a round longer.
#[tokio::test]
async fn a_round_looks_at_a_fixed_number_of_records() {
    for sessions in [100, 3_000] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        let hub = &start.hub;
        // Half of them run a prompt of a person, which is no notice.
        let mut settings = Vec::new();
        for n in 0..sessions {
            let id = format!("sess-{n:04}");
            hub.create_local_session(
                id.clone(),
                "codex".into(),
                "/tmp".into(),
                "t".into(),
                crate::model::SessionOrigin::Web,
                false,
            );
            let one = record_of("cmd-other", "from-a-person").1;
            let value = if n < 200 {
                one
            } else {
                serde_json::Value::Null
            };
            settings.push((persisted_in_flight_key(&id), value));
        }
        hub.load_settings(settings);
        let runtime = connection(hub, Vec::new());
        let copies = hub.full_snapshot_read_counts();
        let (mut look, mut looked) = (Look::default(), Vec::new());
        loop {
            let left = start.ask(&store, &runtime, &mut look, Ok(false)).await;
            looked.push(look.looked);
            if left == Left::Nothing {
                break;
            }
            assert_eq!(left, Left::More);
        }
        assert!(looked.iter().all(|n| *n <= LOOKS), "{looked:?}");
        // One for each session with a record, among them the notice.
        assert_eq!(looked.iter().sum::<usize>(), sessions.min(200) + 1);
        assert_eq!(hub.full_snapshot_read_counts(), copies);
        assert_eq!(start.drafts().len(), 1);
    }
}

/// The message of a person has the ID of the notice. It proves nothing in the memory of
/// this process either, so the text is not dropped.
#[tokio::test]
async fn a_message_of_somebody_else_does_not_show_a_notice() {
    use crate::prompt_origin::{PromptOrigin, origin_from_cmid};
    for (its_own, drafts) in [(false, 1), (true, 0)] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        let [_, peer] = command_and_peer(&store).await;
        start.hub.load_settings(vec![record_of("cmd-3", &peer)]);
        let origin = if its_own {
            origin_from_cmid(Some(&peer))
        } else {
            PromptOrigin::human_composer()
        };
        let update = serde_json::json!({ "sessionUpdate": "user_message_chunk",
            "content": { "type": "text", "text": "something else" }, "promptOrigin": origin });
        let event = crate::core::Event::Update { update };
        start.hub.push_tagged(S, event, Some(peer.clone()));
        assert_eq!(start.hub.shows_notice(S, &peer), Some(drafts == 0));
        assert!(start.recover(&store, Ok(false)).await);
        assert_eq!(start.drafts().len(), drafts, "its own: {its_own}");
        assert!(!start.record());
    }
}

/// A notice of another session under `cmd-1`. Only such a one can have the ID of a message
/// of somebody else, so only there is it not clear whose echo was seen.
async fn unclear(start: &Start, store: &Store) -> String {
    let [_, peer] = command_and_peer(store).await;
    start.hub.load_settings(vec![record_of("cmd-1", &peer)]);
    start.hub.forget_echo_row(S, &peer);
    peer
}

/// Its echo was seen, but the row is gone from memory: nobody knows whose it was.
#[tokio::test]
async fn a_notice_that_is_not_clear_in_memory_keeps_its_record() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let peer = unclear(&start, &store).await;
    assert_eq!(start.hub.shows_notice(S, &peer), None);
    assert!(!start.recover(&store, Ok(false)).await);
    assert!(start.drafts().is_empty() && start.record());
}

/// The recovery of an execution goes on at once and cannot ask again. So the text becomes
/// a draft, which says that the agent may have it.
#[tokio::test]
async fn an_execution_recovery_keeps_a_notice_that_is_not_clear_as_a_draft() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let peer = unclear(&start, &store).await;
    let text = "the whole notice".to_owned();
    let notice = ("cmd-1".to_owned(), text, Vec::new(), peer);
    let (mut preview, stored) = (start.hub)
        .preview_park_recovery_notices(S, std::slice::from_ref(&notice))
        .unwrap();
    assert!(matches!(stored.await, Ok(Ok(true))));
    start.hub.commit_park_recovery_notices(&mut preview);
    let (_, drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
    assert_eq!(drafts.len(), 1);
    assert_eq!(drafts[0].id, "recovery-notice-cmd-1");
    assert_eq!(start.drafts(), ["the whole notice"]);
}

/// The agent answers after all, and the record goes the ordinary way.
#[tokio::test]
async fn nothing_is_kept_about_a_notice_whose_record_is_gone() {
    let directory = tempfile::tempdir().unwrap();
    let (start, store) = first(directory.path()).await;
    let (hub, why) = (&start.hub, "its worker repeats what it did");
    let mut worker = snapshot(S);
    worker.state = crate::runtime_wire::WorkerState::Running;
    worker.current_turn_id = None;
    worker.last_runtime_seq = 9;
    let runtime = connection(hub, vec![worker]);
    assert!(waits(start.round(&store, &runtime).await));
    assert_eq!(hub.known_handoffs().0, 1);
    let command_id = "cmd-1".to_owned();
    let retired = crate::store::InFlightPromptMutation::RetireCommand { command_id };
    hub.mutate_in_flight_prompts(S, retired);
    assert_eq!(hub.known_handoffs().0, 0);
    // A look that had begun before notes its wait too late. The next one clears that.
    hub.has_waited(S, "cmd-1", why);
    assert!(!start.record());
    assert_eq!(hub.known_handoffs().0, 0);
}

/// A change of one session looks only at what is noted about that session.
#[tokio::test]
async fn a_change_of_a_record_does_not_look_at_the_notices_of_other_sessions() {
    let directory = tempfile::tempdir().unwrap();
    let (start, _store) = first(directory.path()).await;
    let (hub, why) = (&start.hub, "its worker repeats what it did");
    for n in 0..500 {
        hub.has_waited(&format!("other-{n}"), "cmd-1", why);
    }
    hub.has_waited(S, "cmd-1", why);
    hub.has_waited(S, "cmd-gone", why);
    let (known, before) = hub.known_handoffs();
    assert_eq!(known, 502);
    let command_id = "cmd-1".to_owned();
    let retired = crate::store::InFlightPromptMutation::RetireCommand { command_id };
    hub.mutate_in_flight_prompts(S, retired);
    let (known, after) = hub.known_handoffs();
    assert_eq!((known, after - before), (500, 2));
}

/// A worker ends with a notice that is not clear, on the way that asks nobody.
#[tokio::test]
async fn every_way_to_the_draft_of_a_notice_makes_the_same_one() {
    use crate::prompt_origin::RequestCaller;
    let text = || "the whole notice".to_owned();
    for (parked_first, is_unclear) in [(true, true), (true, false), (false, false)] {
        let directory = tempfile::tempdir().unwrap();
        let (start, store) = first(directory.path()).await;
        let hub = &start.hub;
        let id = if is_unclear {
            unclear(&start, &store).await
        } else {
            NOTICE.to_owned()
        };
        let notice = ("cmd-1".to_owned(), text(), Vec::new(), id.clone());
        let park = || {
            let cmid = Some(id.clone());
            hub.park_dispatched_draft(S, text(), Vec::new(), cmid, Some("cmd-1"))
        };
        let recover = async || {
            let one = std::slice::from_ref(&notice);
            let (mut preview, stored) = hub.preview_park_recovery_notices(S, one).unwrap();
            assert!(matches!(stored.await, Ok(Ok(true))));
            hub.commit_park_recovery_notices(&mut preview);
        };
        if parked_first {
            assert!(park());
        } else {
            recover().await;
        }
        // The next process knows the draft only by its ID.
        hub.forget_lost_drafts();
        recover().await;
        assert!(!park());
        for caller in [RequestCaller::Person, RequestCaller::agent("other")] {
            hub.activate_all_drafts(S, &caller);
        }
        assert_eq!(start.drafts(), ["the whole notice"]);
        let (_, drafts) = hub.queue_and_drafts(S, |_| true).unwrap();
        assert_eq!(drafts[0].id, "recovery-notice-cmd-1");
    }
}

#[tokio::test]
async fn a_late_echo_removes_the_untouched_draft_of_a_worker_that_ended() {
    let directory = tempfile::tempdir().unwrap();
    let (start, _store) = first(directory.path()).await;
    let cmid = Some(NOTICE.to_owned());
    let text = "the whole notice".to_owned();
    assert!((start.hub).park_dispatched_draft(S, text, Vec::new(), cmid, None));
    let (_, drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
    assert!(drafts[0].id.starts_with("recovery-notice-q"), "{drafts:?}");
    let update = serde_json::json!({ "sessionUpdate": "user_message_chunk",
        "content": { "type": "text", "text": "the whole notice" },
        "promptOrigin": crate::prompt_origin::origin_from_cmid(Some(NOTICE)) });
    let event = crate::core::Event::Update { update };
    start.hub.push_tagged(S, event, Some(NOTICE.to_owned()));
    // As the connection does after each echo.
    start.hub.withdraw_echoed_draft(S, NOTICE);
    assert!(start.drafts().is_empty());
}

#[tokio::test]
async fn a_restart_knows_the_number_of_the_draft_of_a_notice() {
    let directory = tempfile::tempdir().unwrap();
    let (start, _store) = first(directory.path()).await;
    let cmid = Some(NOTICE.to_owned());
    let text = "the whole notice".to_owned();
    assert!((start.hub).park_dispatched_draft(S, text, Vec::new(), cmid, None));
    let (_, mut drafts) = start.hub.queue_and_drafts(S, |_| true).unwrap();
    "recovery-notice-q70".clone_into(&mut drafts[0].id);
    let twice = [drafts[0].clone(), drafts[0].clone()].to_vec();
    let next = Hub::new();
    next.restore_reconciling_runtime(vec![crate::core::RestoredSession {
        meta: start.hub.session_info(S).unwrap().meta,
        log: Vec::new(),
        event_count: 0,
        reached_start: true,
        next_seq: 1,
        queue: Vec::new(),
        drafts: twice,
        config_options: None,
        config_preferences: serde_json::json!({}),
        mobile_review_state: serde_json::json!({}),
        folder_id: None,
        last_event_at_ms: None,
    }]);
    let (_, drafts) = next.queue_and_drafts(S, |_| true).unwrap();
    let ids: Vec<_> = drafts.iter().map(|draft| draft.id.as_str()).collect();
    assert_eq!(ids, ["recovery-notice-q70", "recovery-notice-q71"]);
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
