use super::*;
use crate::core::{Event, PersistenceHealth, StoreSink};
use crate::prompt_origin::DeliveryOrigin;
use crate::runtime_wire::CoreCommand;
use crate::server::ContentBlock;
use crate::server::peer_notices::tests::{fixture, restore_loaded, worker};
use cowboy::sol_delegation_delivery::Claim;
use std::sync::Arc;

const ID: &str = "parent";

fn text(text: &str) -> Value {
    json!({"type":"text","text":text})
}

fn delivery(hub: &Hub, id: &str) -> DeliveryState {
    read(hub.setting(&sol_delegation_delivery::key(id)).as_ref()).unwrap()
}

fn prompt(hub: &Hub, id: &str, cmid: &str, content: Vec<Value>) -> Vec<Value> {
    crate::session_context::prompt_content(
        hub,
        id,
        Some(cmid),
        content
            .into_iter()
            .map(|value| serde_json::from_value::<ContentBlock>(value).unwrap())
            .collect(),
    )
    .unwrap()
}

fn output(hub: &Hub, id: &str, kind: &str) {
    hub.push_tagged_from_worker(
        id,
        Event::Update {
            update: json!({"sessionUpdate":kind,"content":{"type":"text","text":"output"}}),
        },
        None,
    );
}

fn echo(hub: &Hub, id: &str, cmid: &str, blocks: &[Value]) {
    hub.record_prompt_dispatch(
        id,
        cmid.into(),
        DeliveryOrigin::Owner,
        DeliveryOrigin::Owner,
        1,
    );
    hub.set_pending_echo_blocks(id, cmid, blocks.len());
    for (index, block) in blocks.iter().enumerate() {
        hub.push_tagged_from_worker(
            id,
            Event::Update {
                update: json!({"sessionUpdate":"user_message_chunk","content":block}),
            },
            (index == 0).then(|| cmid.to_owned()),
        );
    }
}

fn end(hub: &Hub, id: &str) {
    hub.push(
        id,
        Event::TurnEnd {
            stop_reason: "end_turn".into(),
            usage: None,
        },
    );
}

async fn flush(hub: &Hub) {
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

struct DurableFixture {
    _root: tempfile::TempDir,
    store: Store,
    hub: Hub,
    shutdown: tokio::sync::watch::Sender<bool>,
    writer: tokio::task::JoinHandle<()>,
}

impl DurableFixture {
    async fn new() -> Self {
        let root = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", root.path().to_owned())
            .await
            .unwrap();
        store.migrate().await.unwrap();
        store
            .insert_session(&crate::store::fixtures::session(ID))
            .await
            .unwrap();
        let (hub, shutdown, writer) = Self::start(&store).await;
        Self {
            _root: root,
            store,
            hub,
            shutdown,
            writer,
        }
    }

    async fn start(
        store: &Store,
    ) -> (
        Hub,
        tokio::sync::watch::Sender<bool>,
        tokio::task::JoinHandle<()>,
    ) {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(128, health.clone());
        let hub = Hub::with_store(Some(sink));
        hub.load_settings(store.load_settings().await.unwrap());
        restore_loaded(&hub, store.load_all().await.unwrap().pop().unwrap());
        let (shutdown, stop) = tokio::sync::watch::channel(false);
        let writer = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            rx,
            health,
            stop,
            Some(hub.store_ack_sink()),
        ));
        (hub, shutdown, writer)
    }

    async fn restart(&mut self) {
        self.shutdown.send(true).unwrap();
        (&mut self.writer).await.unwrap();
        (self.hub, self.shutdown, self.writer) = Self::start(&self.store).await;
    }

    async fn finish(self) {
        self.shutdown.send(true).unwrap();
        self.writer.await.unwrap();
    }

    async fn seed(&self, state: &DeliveryState) {
        seed_delivery(&self.hub, &self.store, ID, state).await;
    }

    async fn reconcile(&self) {
        reconcile_in(&self.hub, Some(&self.store), ID)
            .await
            .unwrap();
    }

    async fn durable(&self) -> DeliveryState {
        flush(&self.hub).await;
        read(
            self.store
                .get_setting(&sol_delegation_delivery::key(ID))
                .await
                .unwrap()
                .as_ref(),
        )
        .unwrap()
    }
}

fn reminder(target: bool) -> String {
    format!(
        "<system-reminder>\nCowboy delegation: predecessor reminder {target}\n</system-reminder>"
    )
}

fn pending(cmid: &str, target: bool, delivered: Option<bool>) -> DeliveryState {
    DeliveryState {
        epoch: 3,
        delivered,
        claimed: Some(Claim {
            cmid: cmid.into(),
            target,
            text: reminder(target),
        }),
    }
}

async fn seed_delivery(hub: &Hub, store: &Store, id: &str, delivery: &DeliveryState) {
    let key = sol_delegation_delivery::key(id);
    flush_if_writer(hub).await;
    store.put_setting(&key, &json!(delivery)).await.unwrap();
    hub.load_settings(vec![(key, json!(delivery))]);
}

async fn flush_if_writer(hub: &Hub) {
    if hub.has_store_writer() {
        flush(hub).await;
    }
}

#[tokio::test]
async fn sol_delegation_delivery_fresh_and_legacy_sessions_never_claim_a_new_delta() {
    let fixture = DurableFixture::new().await;
    let hub = &fixture.hub;
    let original = vec![text("plan this")];
    let key = sol_delegation_delivery::key(ID);
    fixture.reconcile().await;
    assert_eq!(prompt(hub, ID, "fresh", original.clone()), original);
    assert!(hub.setting(&key).is_none());
    assert!(fixture.store.get_setting(&key).await.unwrap().is_none());

    // A predecessor opted this session in, but never claimed a reminder.
    let marker_key = sol_delegation_delivery::setting_key(ID);
    let marker = json!({"schema":1,"revision":1,"enabled":true});
    fixture
        .store
        .put_setting(&marker_key, &marker)
        .await
        .unwrap();
    hub.load_settings(vec![(marker_key, marker)]);
    fixture.reconcile().await;
    assert_eq!(prompt(hub, ID, "legacy", original.clone()), original);
    assert!(hub.setting(&key).is_none());

    // Previously confirmed on AND off deltas stay exactly as recorded.
    for target in [true, false] {
        let confirmed = DeliveryState {
            delivered: Some(target),
            ..Default::default()
        };
        fixture.seed(&confirmed).await;
        fixture.reconcile().await;
        assert_eq!(prompt(hub, ID, "next", original.clone()), original);
        assert_eq!(fixture.durable().await, confirmed);
    }
    fixture.finish().await;
}

#[tokio::test]
async fn sol_delegation_delivery_image_only_requeue_and_restart_strip_without_reappending() {
    let mut fixture = DurableFixture::new().await;
    let original = vec![json!({"type":"image","mimeType":"image/png","data":"aW1hZ2U="})];
    let claimed = pending("image-cmid", true, None);
    fixture.seed(&claimed).await;
    let first = vec![original[0].clone(), text(&reminder(true))];
    fixture.restart().await;
    assert_eq!(delivery(&fixture.hub, ID), claimed);
    fixture.hub.requeue_dispatch(
        ID,
        reminder(true),
        first.clone(),
        Some("image-cmid".into()),
        None,
        None,
        true,
    );
    let (queue, _) = fixture.hub.queue_and_drafts(ID, |_| true).unwrap();
    let row = &queue[0];
    assert_eq!(queue.len(), 1);
    assert_eq!(row.cmid.as_deref(), Some("image-cmid"));
    assert_eq!(row.content, original);
    assert_eq!(row.text, "");
    fixture.reconcile().await;
    assert_eq!(fixture.durable().await, claimed);
    assert_eq!(
        prompt(&fixture.hub, ID, "image-cmid", row.content.clone()),
        original
    );
    assert_eq!(
        prompt(&fixture.hub, ID, "image-cmid", first.clone()),
        original
    );
    // The same text on a different cmid is not a generated suffix.
    assert_eq!(prompt(&fixture.hub, ID, "another", first.clone()), first);
    fixture.hub.clear_queue(ID);

    // A predecessor's already-sent prompt can still be echoed/answered after
    // restart. Only that actual carrying echo followed by output confirms it.
    echo(&fixture.hub, ID, "image-cmid", &first);
    flush(&fixture.hub).await;
    fixture.restart().await;
    assert_eq!(fixture.durable().await, claimed);
    output(&fixture.hub, ID, "agent_message_chunk");
    end(&fixture.hub, ID);
    assert_eq!(fixture.durable().await.delivered, Some(true));
    assert!(fixture.durable().await.claimed.is_none());
    fixture.finish().await;
}

#[tokio::test]
async fn sol_delegation_delivery_restart_repairs_answer_written_before_confirmation() {
    let mut fixture = DurableFixture::new().await;
    let pending = pending("carrier", false, Some(true));
    fixture.seed(&pending).await;
    let blocks = vec![text("question"), text(&reminder(false))];
    echo(&fixture.hub, ID, "carrier", &blocks);
    output(&fixture.hub, ID, "tool_call");
    end(&fixture.hub, ID);
    assert_eq!(fixture.durable().await.delivered, Some(false));
    // Crash between the answer commit and its setting confirmation.
    fixture
        .store
        .put_setting(&sol_delegation_delivery::key(ID), &json!(pending))
        .await
        .unwrap();
    fixture.restart().await;
    assert_eq!(delivery(&fixture.hub, ID), pending);
    fixture.reconcile().await;
    let settled = fixture.durable().await;
    assert_eq!(settled.delivered, Some(false));
    assert!(settled.claimed.is_none());
    assert_eq!(
        prompt(&fixture.hub, ID, "next", vec![text("next")]),
        vec![text("next")]
    );
    assert!(super::super::has_legacy_context(&fixture.hub, ID));
    fixture.finish().await;
}

#[tokio::test]
async fn sol_delegation_delivery_clear_retires_marker_and_claim_durably() {
    let mut fixture = DurableFixture::new().await;
    let pending = pending("carrier", true, None);
    fixture.seed(&pending).await;
    let key = sol_delegation_delivery::setting_key(ID);
    let marker = json!({"schema":1,"revision":2,"enabled":true});
    fixture.store.put_setting(&key, &marker).await.unwrap();
    fixture.hub.load_settings(vec![(key.clone(), marker)]);
    let hub = &fixture.hub;
    let (ack, commit) = hub.begin_clear_conversation(ID).unwrap().unwrap();
    assert!(ack.await.unwrap().unwrap());
    hub.finish_clear_conversation(ID, Some(commit));
    hub.end_clear_conversation(ID);
    let cleared = DeliveryState {
        epoch: pending.epoch + 1,
        ..Default::default()
    };
    assert_eq!(fixture.durable().await, cleared);
    assert_eq!(
        fixture.store.get_setting(&key).await.unwrap(),
        Some(json!({"schema":1,"revision":3,"enabled":false}))
    );
    assert!(!super::super::has_legacy_context(hub, ID));
    fixture.restart().await;
    assert!(!super::super::has_legacy_context(&fixture.hub, ID));
    fixture.reconcile().await;
    assert_eq!(fixture.durable().await, cleared);
    let original = vec![text("new conversation")];
    assert_eq!(
        prompt(&fixture.hub, ID, "after-clear", original.clone()),
        original
    );
    fixture.finish().await;
}

#[tokio::test]
async fn sol_delegation_delivery_never_mutates_commands_or_steers() {
    let fixture = crate::server::peer_notices::tests::pinned_fixture().await;
    let meta = fixture.add(ID, "claude-code", false).await;
    let state = &fixture.state;
    let hub = &state.hub;
    super::super::seed_legacy_setting(state, ID, true).await;
    for (cmid, command) in [
        ("slash", vec![text("/cost")]),
        ("compact", vec![text("/co"), text("mpact")]),
        ("nbsp", vec![text("\u{a0}/COMPACT ")]),
    ] {
        assert!(reconcile(state, ID).await.unwrap().is_none());
        assert_eq!(prompt(hub, ID, cmid, command.clone()), command);
        assert!(hub.setting(&sol_delegation_delivery::key(ID)).is_none());
    }
    let mut snapshot = worker(ID, "busy");
    snapshot.supports_current_turn = true;
    snapshot.current_turn_id = Some("active-turn".into());
    let runtime = crate::remote_runtime::RemoteRuntime::for_test(hub.clone(), vec![snapshot]);
    runtime.connect_for_test();
    state
        .runtime_router
        .install(meta.machine_id, runtime.clone());
    let steer = vec![text("continue this direction")];
    let _effect = state
        .supervisor
        .start_steer(ID, steer.clone(), "steer".into(), None, false)
        .unwrap();
    assert!(runtime.pending_for_test().iter().any(|command| matches!(
        command, CoreCommand::Steer { content, cmid, .. } if content == &steer && cmid == "steer"
    )));
    assert!(hub.setting(&sol_delegation_delivery::key(ID)).is_none());
    runtime.disconnect_for_test();
}

#[tokio::test]
async fn sol_delegation_delivery_native_forks_inherit_confirmed_state_or_a_legacy_marker() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let hub = &state.hub;
    let store = state.store.as_ref().unwrap();
    for (source, enabled, delivery, expected_marker) in [
        ("fresh", false, None, false),
        ("marker-only", true, None, true),
        (
            "confirmed",
            false,
            Some(DeliveryState {
                delivered: Some(true),
                ..Default::default()
            }),
            false,
        ),
        (
            "pending-off",
            false,
            Some(pending("unanswered-off", false, Some(true))),
            false,
        ),
        (
            "pending-on",
            false,
            Some(pending("unanswered-on", true, None)),
            true,
        ),
        (
            "cleared",
            false,
            Some(DeliveryState {
                epoch: 4,
                ..Default::default()
            }),
            false,
        ),
    ] {
        fixture.add(source, "claude-code", false).await;
        let target = format!("{source}-fork");
        fixture.add(&target, "claude-code", false).await;
        if source == "pending-on" {
            // A mixed-release staging retry may have an explicit false
            // already written by the old creation snapshot.
            super::super::seed_legacy_setting(state, &target, false).await;
        }
        if enabled {
            super::super::seed_legacy_setting(state, source, true).await;
        }
        if let Some(delivery) = &delivery {
            seed_delivery(hub, store, source, delivery).await;
        }
        let gated = super::super::has_legacy_context(hub, source);
        copy_for_native_fork(state, source, &target).await.unwrap();
        copy_for_native_fork(state, source, &target).await.unwrap(); // staging retry
        let key = sol_delegation_delivery::setting_key(&target);
        assert_eq!(
            super::super::has_legacy_context(hub, &target),
            gated,
            "{source}"
        );
        assert_eq!(
            super::super::setting(hub, &target).map(|marker| marker.enabled),
            expected_marker.then_some(true)
        );
        assert_eq!(store.get_setting(&key).await.unwrap(), hub.setting(&key));
        let inherited = delivery
            .clone()
            .filter(|value| value.delivered.is_some())
            .map(|mut value| {
                value.claimed = None;
                value
            });
        let key = sol_delegation_delivery::key(&target);
        assert_eq!(
            hub.setting(&key),
            inherited.as_ref().map(|value| json!(value))
        );
        assert_eq!(store.get_setting(&key).await.unwrap(), hub.setting(&key));
        assert_eq!(
            hub.setting(&sol_delegation_delivery::key(source)),
            delivery.map(|value| json!(value))
        );
        let message = vec![text("first prompt")];
        assert_eq!(prompt(hub, &target, "first", message.clone()), message);
    }
}

#[tokio::test]
async fn sol_delegation_delivery_native_fork_reconciles_before_copying() {
    let fixture = fixture().await;
    let state = &fixture.state;
    let hub = &state.hub;
    let store = state.store.as_ref().unwrap();
    for id in [ID, "fork", "continuation", "duplicate"] {
        fixture.add(id, "claude-code", false).await;
    }
    let old = pending("legacy-off", false, Some(true));
    let blocks = vec![text("question"), text(&reminder(false))];
    seed_delivery(hub, store, ID, &old).await;
    echo(hub, ID, "legacy-off", &blocks);
    output(hub, ID, "agent_message_chunk");
    end(hub, ID);
    // Simulate a recovered legacy record whose response had already landed.
    seed_delivery(hub, store, ID, &old).await;
    copy_for_native_fork(state, ID, "fork").await.unwrap();
    let confirmed = DeliveryState {
        delivered: Some(false),
        claimed: None,
        ..old
    };
    for id in [ID, "fork"] {
        assert_eq!(delivery(hub, id), confirmed);
        assert_eq!(
            store
                .get_setting(&sol_delegation_delivery::key(id))
                .await
                .unwrap(),
            Some(json!(confirmed))
        );
        assert!(super::super::has_legacy_context(hub, id));
    }
    for id in ["continuation", "duplicate"] {
        assert!(!super::super::has_legacy_context(hub, id));
        assert!(reconcile(state, id).await.unwrap().is_none());
    }
}
