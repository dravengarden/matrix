//! S3 cutover of peer notices: durable single/reminder delivery across
//! restart, atomic waves, legacy S1 adoption with the trusted-provenance
//! gate, signal digests and delivery-cmid rebinding. The roll-forward
//! reconciliation (S3 -> S1 -> S3) is covered next to the recovery sweep in
//! `managed_calls/notice_delivery/tests.rs`.
use super::*;
use crate::core::QueuedMessage;
use crate::prompt_origin::DeliveryOrigin;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::managed_calls::{DispatchGate, before_notice_dispatch};
use crate::store::{NoticeDeliveryState, PeerNoticeKind};

const PLANNER: &str = "planner";

struct Harness {
    fixture: Fixture,
    stop: tokio::sync::watch::Sender<bool>,
    writer: tokio::task::JoinHandle<()>,
}

impl Harness {
    async fn new(targets: &[&str]) -> Self {
        let mut fixture = super::tests::fixture().await;
        fixture.add(PLANNER, "claude-code", false).await;
        for target in targets {
            fixture.add(target, "codex", false).await;
        }
        let (stop, writer) = super::tests::attach_store_hub(&mut fixture);
        fixture.state.hub.set_status(PLANNER, Status::Exited, None);
        Self {
            fixture,
            stop,
            writer,
        }
    }

    fn state(&self) -> &Arc<AppState> {
        &self.fixture.state
    }

    fn store(&self) -> &Store {
        self.state().store.as_ref().unwrap()
    }

    fn queue(&self) -> Vec<QueuedMessage> {
        self.state()
            .hub
            .queue_and_drafts(PLANNER, |_| true)
            .unwrap()
            .0
    }

    async fn flush(&self) {
        assert!(
            self.state()
                .hub
                .store_barrier()
                .unwrap()
                .await
                .unwrap()
                .unwrap()
        );
    }

    /// Stop the Controller and start a fresh one from the durable state, as
    /// a real restart (including startup restore repairs) would.
    async fn restart(&mut self) {
        self.flush().await;
        self.stop.send(true).unwrap();
        (&mut self.writer).await.unwrap();
        let store = self.store().clone();
        let health = Arc::new(crate::core::PersistenceHealth::default());
        let (sink, writes) = crate::core::StoreSink::channel(1024, health.clone());
        let hub = Hub::with_store(Some(sink));
        let (stop, shutdown) = tokio::sync::watch::channel(false);
        self.writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            writes,
            health,
            shutdown.clone(),
            Some(hub.store_ack_sink()),
        ));
        self.stop = stop;
        crate::server::restore_hub_from_store(&store, &hub)
            .await
            .unwrap();
        let state = Arc::get_mut(&mut self.fixture.state).expect("no state clones survive");
        state.hub = hub;
        state.shutdown = shutdown;
    }

    async fn finish(self) {
        self.stop.send(true).unwrap();
        self.writer.await.unwrap();
    }
}

fn watch(target: &str) -> Watch {
    Watch::new(
        PLANNER.into(),
        Some(OWNER_ID.into()),
        target.into(),
        "brief".into(),
        false,
    )
}

fn row(cmid: &str, text: &str, origin: DeliveryOrigin) -> QueuedMessage {
    serde_json::from_value(json!({
        "id": format!("row-{cmid}"),
        "text": text,
        "cmid": cmid,
        "origin": origin,
        "initiator": origin,
    }))
    .unwrap()
}

fn spec<'a>(
    cmid: &'a str,
    kind: PeerNoticeKind,
    text: &'a str,
    watches: Vec<crate::store::PeerWatchKey>,
) -> durable::Spec<'a> {
    durable::Spec {
        sender: PLANNER,
        owner: Some(OWNER_ID),
        cmid,
        kind,
        member_keys: if kind == PeerNoticeKind::SignalDigest {
            Vec::new()
        } else {
            vec!["child:brief".into()]
        },
        startup_failure_json: None,
        text,
        watches,
    }
}

async fn echo(store: &Store, seq: u64, cmid: &str) {
    store
        .upsert_event_batch(
            &[Envelope {
                session_id: PLANNER.into(),
                seq,
                cmid: Some(cmid.into()),
                event: crate::core::Event::Update {
                    update: json!({"sessionUpdate": "user_message_chunk"}),
                },
            }],
            &std::collections::HashMap::new(),
        )
        .await
        .unwrap();
}

async fn proceeds(state: &Arc<AppState>, cmid: &str) {
    assert!(
        matches!(
            before_notice_dispatch(state, PLANNER, Some(cmid)).await,
            DispatchGate::Proceed(Some(_))
        ),
        "{cmid} must claim exactly one dispatch"
    );
}

pub(super) async fn delivered_once_after_restart() {
    let mut harness = Harness::new(&["child"]).await;
    let single = "session-notice:child:brief";
    let (r1, r2) = (format!("{single}:r1"), format!("{single}:r2"));
    // A settled watch commits its notice, the queue copy and the watch
    // retirement together.
    let watch = watch("child");
    harness
        .store()
        .insert_peer_watch(&watch.record)
        .await
        .unwrap();
    let registration =
        registry::Registration::new(harness.state().clone(), reserve().unwrap().unwrap(), &watch);
    let terminal = Terminal::notice("child:brief".into(), "[Matrix] child finished".into());
    recovery::finish_live(
        harness.state(),
        &registration,
        &watch.record,
        Settlement {
            terminal,
            deferrable: false,
        },
    )
    .await;
    drop(registration);
    let ledger = harness
        .store()
        .peer_notice(PLANNER, single)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(ledger.notice_kind, PeerNoticeKind::Single);
    assert_eq!(ledger.ledger.state, NoticeDeliveryState::Enqueued);
    assert!(
        !harness
            .store()
            .peer_watch_exists(PLANNER, "child", "brief", &watch.record.generation)
            .await
            .unwrap(),
        "the watch retires with its notice"
    );
    for reminder in [&r1, &r2] {
        durable::commit(
            harness.state(),
            harness.store(),
            &watch.record,
            spec(
                reminder,
                PeerNoticeKind::Reminder,
                "still waiting",
                Vec::new(),
            ),
        )
        .await
        .unwrap();
    }
    assert_eq!(harness.queue().len(), 3);
    // The previous Controller handed r2 to a worker before it stopped.
    assert!(matches!(
        harness
            .store()
            .begin_call_notice_dispatch(PLANNER, &r2, "cmd-1", 5_000)
            .await
            .unwrap(),
        crate::store::DispatchClaim::Claimed(_)
    ));
    harness.restart().await;

    // Startup restore retired the unclaimed reminder atomically with its
    // queue copy and kept the claimed one for durable reconciliation.
    let cmids: Vec<_> = harness
        .queue()
        .into_iter()
        .filter_map(|row| row.cmid)
        .collect();
    assert_eq!(cmids, vec![single.to_owned(), r2.clone()]);
    let withdrawn = harness
        .store()
        .peer_notice(PLANNER, &r1)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(withdrawn.ledger.state, NoticeDeliveryState::Unknown);
    assert_eq!(withdrawn.ledger.reason.as_deref(), Some("withdrawn"));
    let kept = harness
        .store()
        .peer_notice(PLANNER, &r2)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(kept.ledger.state, NoticeDeliveryState::Enqueued);
    assert!(kept.ledger.dispatch_started_at_ms.is_some());

    // The notice delivers once: one claim, then every repeat is a duplicate.
    proceeds(harness.state(), single).await;
    assert_eq!(
        before_notice_dispatch(harness.state(), PLANNER, Some(single)).await,
        DispatchGate::DropDuplicate
    );
    assert_eq!(
        before_notice_dispatch(harness.state(), PLANNER, Some(&r2)).await,
        DispatchGate::DropDuplicate,
        "a claimed reminder is never resent"
    );
    super::tests::trust_notice_dispatch(
        harness.store(),
        PLANNER,
        single,
        DeliveryOrigin::cowboy("session_notice"),
    )
    .await;
    echo(harness.store(), 10, single).await;
    let settled = harness
        .store()
        .peer_notice(PLANNER, single)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(settled.ledger.state, NoticeDeliveryState::Accepted);
    harness.restart().await;
    assert_eq!(
        before_notice_dispatch(harness.state(), PLANNER, Some(single)).await,
        DispatchGate::DropDuplicate,
        "an echoed notice is never delivered again after restart"
    );
    harness.finish().await;
}

pub(super) async fn wave_legacy_digest_and_collisions() {
    let mut harness = Harness::new(&["a", "b", "c", "child"]).await;
    // 1. A partially tagged S1 batch is grouped before any individual watch
    //    and commits atomically as one `wave` notice.
    let cmid = format!(
        "{}wave:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        "ab".repeat(12)
    );
    let mut records = Vec::new();
    for target in ["a", "b", "c"] {
        let mut record = watch(target).record;
        record.generation = "old-controller".into();
        harness.store().insert_peer_watch(&record).await.unwrap();
        records.push(record);
    }
    let members: Vec<_> = records.iter().map(wave::Member::from).collect();
    for (index, record) in records.iter().enumerate() {
        let mut terminal = Terminal::notice(
            format!("{}:brief", record.target),
            format!(
                "[Matrix] Session {} finished: EndTurn. STATUS: done",
                record.target
            ),
        );
        if index == 1 {
            terminal.set_batch(&cmid, &members);
        }
        recovery::save_terminal(harness.store(), record, &terminal)
            .await
            .unwrap();
    }
    let rows = harness
        .store()
        .peer_watches_before_generation("unrelated-generation")
        .await
        .unwrap();
    let (mut batches, singles) = wave::recover_batches(rows);
    assert!(singles.is_empty(), "no member is delivered individually");
    assert_eq!(batches.len(), 1);
    batches[0].settle(harness.state()).await.unwrap();
    let wave = harness
        .store()
        .peer_notice(PLANNER, &cmid)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(wave.notice_kind, PeerNoticeKind::Wave);
    assert_eq!(wave.member_keys.len(), 3);
    assert!(wave.membership_available);
    assert!(
        harness
            .store()
            .peer_watches_before_generation("unrelated-generation")
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(harness.queue().len(), 1);
    // The wave delivers once and a replayed settle changes nothing.
    batches[0].settle(harness.state()).await.unwrap();
    assert_eq!(harness.queue().len(), 1);

    // 2. S1 left a retired wave and a signal digest queued (their watches
    //    are gone), plus a client message that reuses the reserved prefix.
    let legacy_wave = format!(
        "{}wave:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        "cd".repeat(12)
    );
    let digest = format!(
        "{}signal-digest:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        uuid::Uuid::new_v4()
    );
    let client = "session-notice:child:client-authored";
    let cowboy = DeliveryOrigin::cowboy("session_notice");
    let mut queue = harness.queue();
    queue.push(row(&legacy_wave, "legacy wave text", cowboy.clone()));
    queue.push(row(&digest, "digest text", cowboy.clone()));
    queue.push(row(
        client,
        "typed by a person",
        DeliveryOrigin::peer("someone"),
    ));
    harness.flush().await;
    harness
        .store()
        .update_pending(PLANNER, &queue, &[])
        .await
        .unwrap();
    harness.restart().await;
    assert_eq!(harness.queue().len(), 4);
    proceeds(harness.state(), &legacy_wave).await;
    let adopted = harness
        .store()
        .peer_notice(PLANNER, &legacy_wave)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(adopted.notice_kind, PeerNoticeKind::LegacyWave);
    assert!(!adopted.membership_available);
    assert_eq!(adopted.ledger.notice_text, "legacy wave text");
    assert_eq!(adopted.ledger.completion_id, legacy_wave);
    proceeds(harness.state(), &digest).await;
    let adopted = harness
        .store()
        .peer_notice(PLANNER, &digest)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(adopted.notice_kind, PeerNoticeKind::SignalDigest);
    assert!(!adopted.membership_available);
    assert_eq!(
        before_notice_dispatch(harness.state(), PLANNER, Some(&digest)).await,
        DispatchGate::DropDuplicate
    );
    // The client-authored row is never adopted: it stays an ordinary message.
    assert_eq!(
        before_notice_dispatch(harness.state(), PLANNER, Some(client)).await,
        DispatchGate::Proceed(None)
    );
    assert!(
        harness
            .store()
            .peer_notice(PLANNER, client)
            .await
            .unwrap()
            .is_none()
    );

    // 3. Trusted-provenance gate: a prefix-derived echo without an
    //    authoritative Cowboy dispatch never suppresses a genuine notice.
    let brief = "session-notice:child:brief";
    echo(harness.store(), 20, brief).await;
    assert!(
        !harness
            .store()
            .has_peer_notice_echo(PLANNER, brief)
            .await
            .unwrap()
    );
    let child = watch("child");
    durable::commit(
        harness.state(),
        harness.store(),
        &child.record,
        spec(brief, PeerNoticeKind::Single, "genuine notice", Vec::new()),
    )
    .await
    .unwrap();
    let genuine = harness
        .store()
        .peer_notice(PLANNER, brief)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(genuine.ledger.state, NoticeDeliveryState::Enqueued);
    assert_eq!(genuine.ledger.delivery_cmid, None);
    assert!(
        harness
            .queue()
            .iter()
            .any(|row| row.cmid.as_deref() == Some(brief))
    );

    // 4. A pre-S3 non-Cowboy dispatch occupying the cmid is left untouched
    //    and the notice rebinds to a fresh reserved delivery cmid.
    let taken = "session-notice:child:taken";
    super::tests::trust_notice_dispatch(
        harness.store(),
        PLANNER,
        taken,
        DeliveryOrigin::peer("someone"),
    )
    .await;
    durable::commit(
        harness.state(),
        harness.store(),
        &child.record,
        spec(taken, PeerNoticeKind::Single, "rebound notice", Vec::new()),
    )
    .await
    .unwrap();
    let rebound = harness
        .store()
        .peer_notice(PLANNER, taken)
        .await
        .unwrap()
        .unwrap();
    let delivery = rebound.ledger.delivery_cmid.clone().expect("rebound");
    assert!(delivery.starts_with("session-notice:rebind:"));
    assert_eq!(rebound.ledger.completion_id, taken);
    assert!(
        harness
            .queue()
            .iter()
            .any(|row| row.cmid.as_deref() == Some(delivery.as_str()))
    );
    assert!(
        harness
            .queue()
            .iter()
            .all(|row| row.cmid.as_deref() != Some(taken))
    );
    let untouched = harness
        .store()
        .prompt_dispatch(PLANNER, taken)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(untouched.origin, DeliveryOrigin::peer("someone"));
    proceeds(harness.state(), &delivery).await;

    // 5. A signal digest emitted live uses the same ledger and queue path,
    //    and a trusted echo of its cmid proves it already landed.
    let live_digest = format!(
        "{}signal-digest:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        uuid::Uuid::new_v4()
    );
    durable::commit(
        harness.state(),
        harness.store(),
        &child.record,
        spec(
            &live_digest,
            PeerNoticeKind::SignalDigest,
            "daily digest",
            Vec::new(),
        ),
    )
    .await
    .unwrap();
    let emitted = harness
        .store()
        .peer_notice(PLANNER, &live_digest)
        .await
        .unwrap()
        .unwrap();
    assert_eq!(emitted.notice_kind, PeerNoticeKind::SignalDigest);
    assert!(!emitted.membership_available);
    assert!(emitted.member_keys.is_empty());
    let echoed = format!(
        "{}signal-digest:{}",
        crate::agent_model::PEER_NOTICE_PREFIX,
        uuid::Uuid::new_v4()
    );
    super::tests::trust_notice_dispatch(harness.store(), PLANNER, &echoed, cowboy).await;
    echo(harness.store(), 30, &echoed).await;
    let before = harness.queue().len();
    durable::commit(
        harness.state(),
        harness.store(),
        &child.record,
        spec(
            &echoed,
            PeerNoticeKind::SignalDigest,
            "already delivered",
            Vec::new(),
        ),
    )
    .await
    .unwrap();
    assert_eq!(
        harness.queue().len(),
        before,
        "an echoed digest is not queued again"
    );
    harness.finish().await;
}

/// Whether a notice arrived is not known while the session cannot be read:
/// neither a new notice nor one from an earlier release goes out.
pub(super) async fn an_unreadable_session_gets_no_notice() {
    let mut harness = Harness::new(&["child"]).await;
    let legacy = "session-notice:child:legacy";
    let cowboy = DeliveryOrigin::cowboy("session_notice");
    harness.flush().await;
    let queue = [row(legacy, "from an earlier release", cowboy)];
    let saved = harness.store().update_pending(PLANNER, &queue, &[]);
    saved.await.unwrap();
    harness.restart().await;
    let store = harness.store();
    let known = async |cmid: &str| store.peer_notice(PLANNER, cmid).await.unwrap().is_some();
    let watch = watch("child");
    let fresh = "session-notice:child:brief";
    let commit = || {
        let spec = spec(fresh, PeerNoticeKind::Single, "finished", Vec::new());
        durable::commit(harness.state(), store, &watch.record, spec)
    };

    store.hide_transcript(PLANNER, true).await.unwrap();
    assert!(commit().await.is_err());
    assert!(!known(fresh).await);
    for _ in 0..2 {
        let gate = before_notice_dispatch(harness.state(), PLANNER, Some(legacy)).await;
        assert!(matches!(gate, DispatchGate::Requeue(_)), "{gate:?}");
        assert!(!known(legacy).await);
    }
    assert_eq!(harness.queue().len(), 1);

    store.hide_transcript(PLANNER, false).await.unwrap();
    commit().await.unwrap();
    assert!(known(fresh).await);
    assert_eq!(harness.queue().len(), 2);
    proceeds(harness.state(), legacy).await;
    harness.finish().await;
}
