//! The automatic cleanup uses the real peer watch, pending writer and
//! reversible Trash transaction, not a separate deletion path.
use super::*;
use crate::core::{PersistenceHealth, SessionMeta, StoreSink};
use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::session_folders::FolderActor;

struct Writer {
    stop: watch::Sender<bool>,
    task: tokio::task::JoinHandle<()>,
}

impl Writer {
    fn start(store: &Store) -> (Hub, Self) {
        let health = Arc::new(PersistenceHealth::default());
        let (sink, rx) = StoreSink::channel(8192, health.clone());
        let hub = Hub::with_store(Some(sink));
        let (stop, shutdown) = watch::channel(false);
        let task = tokio::spawn(crate::server::background_jobs::run_store_writer_with_acks(
            store.clone(),
            rx,
            health,
            shutdown,
            Some(hub.store_ack_sink()),
        ));
        (hub, Self { stop, task })
    }

    async fn finish(self) {
        self.stop.send(true).unwrap();
        self.task.await.unwrap();
    }
}

async fn flush(hub: &Hub) {
    assert!(hub.store_barrier().unwrap().await.unwrap().unwrap());
}

fn meta(id: &str, owner: Option<&str>, created: i64) -> SessionMeta {
    serde_json::from_value(json!({
        "id": id, "title": id, "provider": "codex", "cwd": "/tmp",
        "status": "exited", "machine_id": "hawk", "owner_user_id": owner,
        "created_at_ms": created,
    }))
    .unwrap()
}

async fn add(
    store: &Store,
    hub: &Hub,
    id: &str,
    owner: Option<&str>,
    created: i64,
    parent: Option<(&str, &str)>,
) {
    let meta = meta(id, owner, created);
    store.insert_session(&meta).await.unwrap();
    assert!(hub.project_persisted_session(meta));
    if let Some((parent, task)) = parent {
        let (key, value) = if task.is_empty() {
            (
                format!(
                    "{}{id}",
                    crate::core::settings_keys::SESSION_CREATED_BY_PREFIX
                ),
                json!(parent),
            )
        } else {
            (
                format!("{}{id}", crate::core::settings_keys::DELEGATION_TASK_PREFIX),
                json!({"planner":parent,"task_id":task}),
            )
        };
        hub.set_setting(key, value);
        hub.refresh_session_sidebar_meta(id);
    }
}

fn fail(hub: &Hub, id: &str, initial: Option<DeliveryOrigin>) {
    if let Some(origin) = initial {
        hub.requeue_prompt(
            id,
            "initial brief".into(),
            vec![],
            Some(format!("execution-initial:{id}")),
            Some(origin.clone()),
            Some(origin),
        );
    }
    hub.set_status(
        id,
        Status::Exited,
        Some("Ready; starts when a message is sent".into()),
    );
    hub.set_status(id, Status::Starting, None);
    hub.set_status(id, Status::Starting, None);
    hub.set_status(
        id,
        Status::Crashed,
        Some("worker exited before readiness".into()),
    );
    hub.set_status(
        id,
        Status::Crashed,
        Some("worker exited before readiness".into()),
    );
}

fn turn_end(hub: &Hub, parent: &str, reason: &str) {
    hub.push(
        parent,
        Event::TurnEnd {
            stop_reason: reason.into(),
            usage: None,
        },
    );
}

fn echo_notice(hub: &Hub, parent: &str, cmid: &str) {
    hub.remove_queued_by_cmid(parent, cmid);
    let origin = DeliveryOrigin::cowboy("session_notice");
    hub.record_prompt_dispatch(parent, cmid.into(), origin.clone(), origin, 1);
    hub.push_tagged_from_worker(parent, Event::Update { update: json!({
        "sessionUpdate":"user_message_chunk", "content":{"type":"text","text":"failure notice"}
    }) }, Some(cmid.into()));
}

fn actor() -> FolderActor {
    FolderActor {
        user_id: Some(OWNER_ID.into()),
        sees_all: false,
    }
}

async fn fixture_writer() -> (Fixture, Writer) {
    let mut fixture = super::tests::fixture().await;
    let (hub, writer) = Writer::start(fixture.state.store.as_ref().unwrap());
    install_hub(&mut fixture, hub, &writer);
    (fixture, writer)
}

fn install_hub(fixture: &mut Fixture, hub: Hub, writer: &Writer) {
    let state = Arc::get_mut(&mut fixture.state).unwrap();
    state.supervisor = Arc::new(Supervisor::new(
        hub.clone(),
        fixture._root.path().to_owned(),
        0,
        state.runtime_router.clone(),
    ));
    state.hub = hub;
    state.shutdown = writer.stop.subscribe();
}

async fn fixture_add(fixture: &Fixture, id: &str, created: i64, parent: Option<(&str, &str)>) {
    add(
        fixture.state.store.as_ref().unwrap(),
        &fixture.state.hub,
        id,
        Some(OWNER_ID),
        created,
        parent,
    )
    .await;
}

/// A store that is slow puts a cleanup off. The retention pass repeats it.
async fn until_cleaned(fixture: &Fixture, ids: &[&str]) {
    let hub = &fixture.state.hub;
    let cleaned = async {
        while !ids.iter().all(|id| hub.session_is_trashed(id)) {
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
            session_trash::reap_startup_failures(&fixture.state, None).await;
        }
    };
    let long = std::time::Duration::from_secs(300);
    let done = tokio::time::timeout(long, cleaned).await;
    done.unwrap_or_else(|_| panic!("{ids:?} are not all in the Trash"));
}

#[tokio::test]
async fn pause_auto_delete_survives_restart_and_keeps_unknown_trash_and_alerts() {
    let (mut fixture, writer) = fixture_writer().await;
    let owner = crate::server::ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let state = &fixture.state;
    let store = state.store.as_ref().unwrap().clone();
    for id in ["human", "retired", "unknown", "alert", "agent"] {
        fixture_add(&fixture, id, 1, None).await;
    }
    let change = crate::store::preferences::PreferenceChange {
        scope: "trash".into(),
        expected_revision: 0,
        changes: json!({"retention_days": 37}),
    };
    store
        .update_preferences(OWNER_ID, "longer-retention", &change)
        .await
        .unwrap();
    state.hub.set_session_trigger(
        "alert",
        Some(
            serde_json::from_value(json!({
                "kind": "alert.triage.v1", "source": "monitor", "outcome": "resolved",
                "settled_at_ms": 1, "auto_trash_at_ms": 2
            }))
            .unwrap(),
        ),
    );
    session_trash::trash(state, &owner, &[], &["human".into()])
        .await
        .unwrap();
    session_trash::retire(state, &owner, "retired")
        .await
        .unwrap();
    session_trash::trash_as(
        state,
        &owner,
        &RequestCaller::Automation,
        &[],
        &["agent".into()],
    )
    .await
    .unwrap();
    flush(&state.hub).await;
    let at = state
        .hub
        .session_info("human")
        .unwrap()
        .meta
        .trashed_at_ms
        .unwrap();
    writer.finish().await;
    // As written by a release without origin information, including a queued retry.
    store
        .set_sessions_trashed(&["unknown".into()], Some(at))
        .await
        .unwrap();
    store
        .put_setting(
            "session_waiting_deletion:unknown",
            &json!({"trashed_at_ms": at, "reason": null}),
        )
        .await
        .unwrap();
    let (hub, writer) = Writer::start(&store);
    crate::server::restore_hub_from_store(&store, &hub)
        .await
        .unwrap();
    install_hub(&mut fixture, hub, &writer);
    let state = &fixture.state;
    let stored = store.preferences(OWNER_ID, "trash").await.unwrap();
    assert_eq!(
        crate::store::preferences::trash_retention_days(stored.as_ref()),
        37
    );
    let deadline = at + 37 * 86_400_000;
    session_trash::retention_pass(state, deadline - 1).await;
    assert!(state.hub.session_is_trashed("human"));
    assert!(
        state
            .hub
            .expired_trigger_sessions(deadline)
            .iter()
            .any(|id| id == "alert")
    );
    session_trash::retention_pass(state, deadline + 1).await;
    assert!(state.hub.session_info("human").is_none());
    session_trash::retention_pass(state, i64::MAX).await;
    assert!(!state.hub.session_is_trashed("alert"));
    assert!(state.hub.session_info("alert").is_some());
    for id in ["retired", "unknown", "agent"] {
        assert!(state.hub.session_is_trashed(id), "{id}");
    }
    flush(&state.hub).await;
    // Rollback reader: the pre-pause session columns and deletion filter,
    // on a separate connection with no knowledge of the new settings.
    {
        let db =
            crate::actor_ledger::Connection::open(fixture._root.path().join("capabilities.sqlite"))
                .unwrap();
        for id in ["retired", "unknown", "agent", "alert"] {
            let old: Option<i64> = db
                .query_row(
                    "SELECT trashed_at_ms FROM sessions WHERE id = ?1 AND deleted_at_ms IS NULL",
                    [id],
                    |row| row.get(0),
                )
                .unwrap();
            assert_eq!(old, state.hub.session_info(id).unwrap().meta.trashed_at_ms);
        }
    }
    session_trash::tests::empty_inventory(state, "retired");
    session_trash::delete_now(state, "retired").unwrap();
    assert!(state.hub.session_info("retired").is_none());
    writer.finish().await;
}

async fn deliver_failure(fixture: &Fixture, target: &str) -> String {
    let state = &fixture.state;
    let watch = Watch::new(
        "parent".into(),
        Some(OWNER_ID.into()),
        target.into(),
        format!("execution-initial:{target}"),
        true,
    );
    let registration =
        registry::Registration::new(state.clone(), reserve().unwrap().unwrap(), &watch);
    recovery::persist(state, state.store.as_ref().unwrap(), &watch.record).await;
    let (terminal, result) = completion(state, &watch, &Outcome::Stopped(Status::Crashed), None)
        .await
        .unwrap();
    assert_eq!(result.unwrap()["stop_reason"], "crashed");
    assert!(terminal.startup_failure_seq().is_some());
    recovery::finish_live(state, &registration, &watch.record, terminal.into()).await;
    format!("session-notice:{target}:execution-initial:{target}")
}

#[tokio::test]
async fn startup_failure_superseding_creation_uses_reversible_trash_and_preserves_notice() {
    let (fixture, writer) = fixture_writer().await;
    let hub = &fixture.state.hub;
    fixture_add(&fixture, "parent", 1, None).await;
    fixture_add(&fixture, "other-parent", 1, None).await;
    for (id, parent, task, created) in [
        ("unused", "parent", "task", 2),
        ("empty", "parent", "task", 3),
        ("drafted", "parent", "task", 4),
        ("queued", "parent", "task", 5),
        ("edited", "parent", "task", 6),
        ("mid-turn", "parent", "task", 7),
        ("pinned", "parent", "task", 8),
        ("editing", "parent", "task", 9),
        ("foreign", "other-parent", "task", 10),
        ("different", "parent", "different-task", 11),
        ("spawned", "parent", "", 12),
        ("newer", "parent", "task", 99),
    ] {
        fixture_add(&fixture, id, created, Some((parent, task))).await;
        let origin = match id {
            "empty" => None,
            "edited" => Some(DeliveryOrigin::Owner),
            _ => Some(DeliveryOrigin::peer(parent)),
        };
        fail(hub, id, origin);
    }
    hub.add_draft(
        "drafted",
        "keep my draft".into(),
        vec![],
        None,
        &RequestCaller::Person,
    );
    hub.requeue_prompt(
        "queued",
        "keep my message".into(),
        vec![],
        Some("owner-message".into()),
        Some(DeliveryOrigin::Owner),
        Some(DeliveryOrigin::Owner),
    );
    hub.set_status("mid-turn", Status::Busy, None);
    hub.set_status("mid-turn", Status::Crashed, None);
    let mut snapshot = super::tests::worker("pinned", "running");
    snapshot.reports_worker_pins = true;
    snapshot.worker_pinned_background_tasks = Some(1);
    hub.observe_worker_background_snapshot(&snapshot);
    assert!(hub.session_info("pinned").unwrap().meta.worker_pinned);
    hub.set_queue_editing(
        "editing",
        Some(
            hub.queue_and_drafts("editing", |_| true).unwrap().0[0]
                .id
                .clone(),
        ),
    );

    hub.sync_apply_as(
        &actor(),
        "folders",
        "create".into(),
        "create",
        &json!({"id":"work","name":"Work"}),
    )
    .unwrap();
    hub.sync_apply_as(
        &actor(),
        "folders",
        "place".into(),
        "place",
        &json!({"session_ids":["unused"],"folder":"work"}),
    )
    .unwrap();

    // A repeated Starting report is one lifecycle fact. Preserve every
    // canonical event (including both terminal failure reports) through Trash.
    let history_before = serde_json::to_value(hub.snapshot("unused").unwrap().0).unwrap();
    assert_eq!(history_before.as_array().unwrap().len(), 4);
    fixture_add(&fixture, "replacement", 20, Some(("parent", "task"))).await;
    // This is the real successful Agent API after-create path even with
    // notify:false. It does not depend on the new worker's own outcome.
    let receipt = after_create(
        &fixture.state,
        None,
        "parent",
        json!({"http_status":200,"result":{"session_id":"replacement"}}),
        &mut Wait::default(),
    )
    .await;
    assert_eq!(receipt["http_status"], 200);
    until_cleaned(&fixture, &["empty"]).await;
    assert!(!hub.session_is_trashed("unused"));
    for id in [
        "drafted",
        "queued",
        "edited",
        "mid-turn",
        "pinned",
        "editing",
        "foreign",
        "different",
        "spawned",
        "newer",
        "replacement",
    ] {
        assert!(!hub.session_is_trashed(id), "{id} must remain live");
    }
    assert_eq!(
        hub.session_folder_placement("unused").as_deref(),
        Some("work")
    );
    assert_eq!(hub.session_info("unused").unwrap().event_count, 4);
    assert_eq!(
        serde_json::to_value(hub.snapshot("unused").unwrap().0).unwrap(),
        history_before
    );
    assert_eq!(hub.session_info("unused").unwrap().queue_count, 1);
    assert_eq!(
        hub.prompt_progress("unused", "execution-initial:unused"),
        PromptProgress::Stopped(Status::Crashed)
    );

    // Superseding before the original watch settles cannot turn its failure
    // into a withdrawn/gone outcome or discard the carrying notice.
    let cmid = deliver_failure(&fixture, "unused").await;
    assert!(
        hub.queue_and_drafts("parent", |_| true)
            .unwrap()
            .0
            .iter()
            .any(|row| row.cmid.as_deref() == Some(&cmid))
    );
    // A person can still put it in Trash and restore the original text.
    session_trash::trash(
        &fixture.state,
        &crate::server::ProductPrincipal {
            user_id: OWNER_ID.into(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        },
        &[],
        &["unused".into()],
    )
    .await
    .unwrap();
    hub.restore_items(&actor(), &[], &["unused".into()])
        .unwrap();
    echo_notice(hub, "parent", &cmid);
    turn_end(hub, "parent", "end_turn");
    session_trash::reap_startup_failures(&fixture.state, None).await;
    assert!(!hub.session_is_trashed("unused"));
    assert_eq!(
        hub.prompt_progress("unused", "execution-initial:unused"),
        PromptProgress::Drafted
    );
    flush(hub).await;
    let rows = fixture
        .state
        .store
        .as_ref()
        .unwrap()
        .load_all()
        .await
        .unwrap();
    let unused = rows.iter().find(|row| row.meta.id == "unused").unwrap();
    assert!(unused.meta.trashed_at_ms.is_none());
    // The history is as it was, and one line more says why the prompt is a draft.
    let history = serde_json::to_value(&unused.events).unwrap();
    let (history, before) = (
        history.as_array().unwrap(),
        history_before.as_array().unwrap(),
    );
    assert_eq!(history[..before.len()], before[..]);
    assert_eq!(history.len(), before.len() + 1);
    assert!(
        history[before.len()]
            .to_string()
            .contains("Automatic message not sent")
    );
    assert_eq!((unused.queue.len(), unused.drafts.len()), (0, 1));
    assert!(
        rows.iter()
            .find(|row| row.meta.id == "empty")
            .unwrap()
            .meta
            .trashed_at_ms
            .is_some()
    );
    writer.finish().await;
}

/// What goes wrong in the store while a failed launch goes to the Trash.
#[derive(Clone, Copy, Debug)]
enum Trouble {
    /// Another writer holds it for longer than the cleanup waits.
    Slow,
    /// It refuses the move.
    Refuses,
}

/// The cleanup of the moment does not get through. The next retention pass moves the
/// session, and no later one does it again.
async fn a_cleanup_that_was_put_off(trouble: Trouble) {
    let (fixture, writer) = fixture_writer().await;
    let (state, hub) = (&fixture.state, &fixture.state.hub);
    fixture_add(&fixture, "parent", 1, None).await;
    fixture_add(&fixture, "unused", 2, Some(("parent", "task"))).await;
    fail(hub, "unused", None);
    fixture_add(&fixture, "replacement", 20, Some(("parent", "task"))).await;
    flush(hub).await;
    let path = fixture._root.path().join("capabilities.sqlite");
    let other = crate::actor_ledger::Connection::open(path).unwrap();
    other
        .execute_batch(
            "CREATE TABLE moves (id TEXT);
             CREATE TRIGGER counts_moves AFTER UPDATE ON sessions
             WHEN NEW.trashed_at_ms IS NOT NULL AND OLD.trashed_at_ms IS NOT NEW.trashed_at_ms
             BEGIN INSERT INTO moves VALUES (NEW.id); END;",
        )
        .unwrap();
    let (begin, end) = match trouble {
        Trouble::Slow => ("BEGIN IMMEDIATE", "ROLLBACK"),
        Trouble::Refuses => (
            "CREATE TRIGGER no_moves BEFORE UPDATE ON sessions
             WHEN NEW.trashed_at_ms IS NOT NULL
             BEGIN SELECT RAISE(ABORT, 'no space'); END",
            "DROP TRIGGER no_moves",
        ),
    };
    other.execute_batch(begin).unwrap();
    let receipt = json!({"http_status":200,"result":{"session_id":"replacement"}});
    after_create(state, None, "parent", receipt, &mut Wait::default()).await;
    other.execute_batch(end).unwrap();
    assert!(!hub.session_is_trashed("unused"), "{trouble:?}");
    assert_eq!(hub.startup_failure_cleanup_candidates(None).len(), 1);

    flush(hub).await;
    let mut at = None;
    for _ in 0..3 {
        session_trash::retention_pass(state, chrono::Utc::now().timestamp_millis()).await;
        let now = hub.session_info("unused").unwrap().meta.trashed_at_ms;
        assert!(now.is_some(), "{trouble:?}: the cleanup is lost");
        assert_eq!(*at.get_or_insert(now), now);
        assert!(hub.startup_failure_cleanup_candidates(None).is_empty());
    }
    flush(hub).await;
    let count = "SELECT count(*), max(id) FROM moves";
    let moved = other.query_row(count, [], |row| Ok((row.get(0)?, row.get(1)?)));
    assert_eq!(moved.unwrap(), (1_i64, "unused".to_owned()));
    assert!(!hub.session_is_trashed("replacement"));
    drop(other);
    writer.finish().await;
}

#[tokio::test]
async fn a_cleanup_that_a_slow_store_puts_off_comes_once_later() {
    a_cleanup_that_was_put_off(Trouble::Slow).await;
}

#[tokio::test]
async fn a_cleanup_that_the_store_refuses_comes_once_later() {
    a_cleanup_that_was_put_off(Trouble::Refuses).await;
}

#[tokio::test]
async fn startup_failure_notice_waits_for_recipient_turn_and_survives_restart() {
    let (mut fixture, writer) = fixture_writer().await;
    fixture_add(&fixture, "parent", 1, None).await;
    fixture_add(&fixture, "child", 2, Some(("parent", ""))).await;
    fail(
        &fixture.state.hub,
        "child",
        Some(DeliveryOrigin::peer("parent")),
    );
    let cmid = deliver_failure(&fixture, "child").await;
    // A successfully persisted, settled watch is not yet consumption.
    turn_end(&fixture.state.hub, "parent", "end_turn");
    session_trash::reap_startup_failures(&fixture.state, Some("parent")).await;
    assert!(!fixture.state.hub.session_is_trashed("child"));
    super::tests::trust_notice_dispatch(
        fixture.state.store.as_ref().unwrap(),
        "parent",
        &cmid,
        DeliveryOrigin::cowboy("session_notice"),
    )
    .await;
    echo_notice(&fixture.state.hub, "parent", &cmid);
    turn_end(&fixture.state.hub, "parent", "cancelled");
    session_trash::reap_startup_failures(&fixture.state, Some("parent")).await;
    assert!(!fixture.state.hub.session_is_trashed("child"));
    flush(&fixture.state.hub).await;
    writer.finish().await;

    let store = fixture.state.store.as_ref().unwrap().clone();
    let (hub, writer) = Writer::start(&store);
    crate::server::restore_hub_from_store(&store, &hub)
        .await
        .unwrap();
    install_hub(&mut fixture, hub, &writer);
    let hub = &fixture.state.hub;
    assert!(hub.session_info("child").unwrap().meta.startup_failed);
    assert_eq!(
        hub.startup_failure_cleanup_candidates(Some("parent")).len(),
        1
    );

    // A long later turn may evict the original echo. The cleanup uses cold
    // evidence rather than mistaking dispatch provenance for consumption.
    // Simulate the runtime's first event admission after restart.
    assert!(hub.ensure_resident("parent", "test").await.unwrap());
    for index in 0..(cowboy::model::HOT_TAIL + cowboy::model::HOT_TAIL_TRIM_BATCH + 64) {
        hub.push(
            "parent",
            Event::Lifecycle {
                status: Status::Running,
                detail: Some(index.to_string()),
            },
        );
    }
    turn_end(hub, "parent", "EndTurn");
    flush(hub).await;
    assert_eq!(hub.startup_notice_consumed("parent", &cmid), None);
    assert!(
        store
            .startup_notice_consumed("parent", &cmid)
            .await
            .unwrap()
    );
    session_trash::reap_startup_failures(&fixture.state, Some("parent")).await;
    assert!(!hub.session_is_trashed("child"));
    assert_eq!(hub.session_info("child").unwrap().queue_count, 1);
    session_trash::retention_pass(&fixture.state, i64::MAX).await;
    assert!(!hub.session_is_trashed("child"));
    let (queue, _) = hub.queue_and_drafts("child", |_| true).unwrap();
    assert_eq!(queue[0].text, "initial brief");
    let old = store
        .load_all()
        .await
        .unwrap()
        .into_iter()
        .find(|r| r.meta.id == "child")
        .unwrap();
    assert!(old.meta.trashed_at_ms.is_none());
    assert_eq!(old.queue[0].text, "initial brief");
    writer.finish().await;
}

#[tokio::test]
async fn startup_failure_batched_notice_uses_actual_carrier_and_draft_guard() {
    let (fixture, writer) = fixture_writer().await;
    let state = &fixture.state;
    let hub = &state.hub;
    fixture_add(&fixture, "parent", 1, None).await;
    for target in ["child", "sibling"] {
        fixture_add(&fixture, target, 2, Some(("parent", target))).await;
        fail(hub, target, Some(DeliveryOrigin::peer("parent")));
    }
    let waves = wave::Waves::default();
    let mut tickets = Vec::new();
    for target in ["child", "sibling"] {
        let watch = Watch::new(
            "parent".into(),
            Some(OWNER_ID.into()),
            target.into(),
            format!("execution-initial:{target}"),
            true,
        );
        recovery::persist(state, state.store.as_ref().unwrap(), &watch.record).await;
        let (terminal, _) = completion(state, &watch, &Outcome::Stopped(Status::Crashed), None)
            .await
            .unwrap();
        tickets.push(waves.push(
            hub,
            wave::Notice {
                record: watch.record,
                terminal,
            },
            false,
            1,
        ));
    }
    for ticket in tickets {
        ticket.deliver(state).await;
    }
    let (queue, _) = hub.queue_and_drafts("parent", |_| true).unwrap();
    let cmid = queue[0].cmid.as_deref().unwrap();
    assert!(cmid.starts_with("session-notice:wave:"));
    assert_eq!(queue.len(), 1);
    for candidate in hub.startup_failure_cleanup_candidates(Some("parent")) {
        assert_eq!(candidate.notice_cmid.as_deref(), Some(cmid));
    }
    // No confirmation on a later unrelated turn before the notice's echo.
    turn_end(hub, "parent", "end_turn");
    session_trash::reap_startup_failures(state, Some("parent")).await;
    assert!(!hub.session_is_trashed("child"));
    hub.add_draft(
        "sibling",
        "my new work".into(),
        vec![],
        None,
        &RequestCaller::Person,
    );
    echo_notice(hub, "parent", cmid);
    turn_end(hub, "parent", "end_turn");
    session_trash::reap_startup_failures(state, Some("parent")).await;
    assert!(!hub.session_is_trashed("child"));
    assert!(!hub.session_is_trashed("sibling"));
    writer.finish().await;
}

async fn durable_startup_failure_contract(url: &str, root: &std::path::Path) {
    let store = Store::connect(url, root.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    let (hub, writer) = Writer::start(&store);
    add(&store, &hub, "parent", None, 1, None).await;
    // Legacy rows have lifecycle-only evidence, not our checkpoint.
    let mut legacy = meta("legacy", None, 2);
    legacy.status = Status::Crashed;
    store.insert_session(&legacy).await.unwrap();
    store
        .put_setting("session_created_by:legacy", &json!("parent"))
        .await
        .unwrap();
    let events: Vec<_> = [
        Status::Exited,
        Status::Starting,
        Status::Starting,
        Status::Crashed,
        Status::Crashed,
    ]
    .into_iter()
    .enumerate()
    .map(|(seq, status)| Envelope {
        session_id: "legacy".into(),
        seq: seq as u64,
        cmid: None,
        event: Event::Lifecycle {
            status,
            detail: None,
        },
    })
    .collect();
    store
        .upsert_event_batch(&events, &HashMap::from([("legacy".into(), 5)]))
        .await
        .unwrap();

    add(&store, &hub, "long", None, 3, Some(("parent", "task"))).await;
    for index in 0..(cowboy::model::HOT_TAIL + cowboy::model::HOT_TAIL_TRIM_BATCH + 64) {
        hub.push(
            "long",
            Event::Lifecycle {
                status: Status::Starting,
                detail: Some(index.to_string()),
            },
        );
    }
    fail(&hub, "long", None);
    assert!(hub.session_info("long").unwrap().meta.startup_failed);
    add(&store, &hub, "worked", None, 4, Some(("parent", "task"))).await;
    fail(&hub, "worked", None);
    hub.set_status("worked", Status::Busy, None);
    turn_end(&hub, "worked", "end_turn");
    hub.clear_transcript("worked");
    fail(&hub, "worked", None);
    flush(&hub).await;
    let cold = Hub::new();
    crate::server::restore_hub_from_store(&store, &cold)
        .await
        .unwrap();
    assert!(cold.session_info("legacy").unwrap().meta.startup_failed);
    assert!(cold.session_info("long").unwrap().meta.startup_failed);
    assert!(!cold.session_info("worked").unwrap().meta.startup_failed);
    let rows = store.load_all().await.unwrap();
    assert!(
        !rows
            .iter()
            .find(|row| row.meta.id == "long")
            .unwrap()
            .reached_start
    );

    // The SQL lock checks exact current pending work, not merely a stale
    // Controller admission. A durable draft that arrived before Trash wins.
    add(&store, &hub, "guard", None, 5, Some(("parent", "task"))).await;
    fail(&hub, "guard", None);
    let expected =
        crate::store::StartupFailureTrashCheck::new(hub.next_event_seq("guard").unwrap(), &[]);
    let ids = vec!["guard".to_owned()];
    hub.add_draft(
        "guard",
        "Late owner draft".into(),
        vec![],
        None,
        &RequestCaller::Person,
    );
    flush(&hub).await;
    assert!(
        !store
            .trash_idle_sessions_checked(&ids, &[], &[], 100, Some(&expected))
            .await
            .unwrap()
    );
    hub.clear_drafts("guard");
    flush(&hub).await;
    assert!(
        store
            .trash_idle_sessions_checked(&ids, &[], &[], 100, Some(&expected))
            .await
            .unwrap()
    );

    let notice = "session-notice:legacy:initial:legacy";
    // A client message reusing the prefix proves nothing...
    turn_end(&hub, "parent", "end_turn");
    echo_notice(&hub, "parent", notice);
    flush(&hub).await;
    turn_end(&hub, "parent", "end_turn");
    flush(&hub).await;
    assert!(
        !store
            .startup_notice_consumed("parent", notice)
            .await
            .unwrap(),
        "an echo without an authoritative Cowboy dispatch is not a Controller notice"
    );
    // ...until an authoritative Cowboy dispatch backs the cmid.
    super::tests::trust_notice_dispatch(
        &store,
        "parent",
        notice,
        DeliveryOrigin::cowboy("session_notice"),
    )
    .await;
    assert!(
        store
            .startup_notice_consumed("parent", notice)
            .await
            .unwrap()
    );

    // A turn after an initially failed launch invalidates the checkpoint
    // immediately and across storage restore, including after Clear.
    hub.set_status("long", Status::Busy, None);
    turn_end(&hub, "long", "end_turn");
    hub.clear_transcript("long");
    fail(&hub, "long", None);
    flush(&hub).await;
    let cold = Hub::new();
    crate::server::restore_hub_from_store(&store, &cold)
        .await
        .unwrap();
    assert!(!cold.session_info("long").unwrap().meta.startup_failed);
    writer.finish().await;
}

#[tokio::test]
async fn sqlite_startup_failure_projection_and_trash_contract() {
    let root = tempfile::tempdir().unwrap();
    durable_startup_failure_contract(
        &format!("sqlite://{}", root.path().join("startup.sqlite").display()),
        root.path(),
    )
    .await;
}

#[tokio::test]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_startup_failure_projection_and_trash_contract() {
    let root = tempfile::tempdir().unwrap();
    let url = std::env::var("COWBOY_TEST_POSTGRES_URL").expect("isolated empty database");
    durable_startup_failure_contract(&url, root.path()).await;
}
