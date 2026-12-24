use super::*;
use crate::agent_model::Status;
use crate::prompt_origin::RequestCaller;
use crate::server::capability_exposure::test_support::{Fixture, OWNER_ID};
use crate::server::peer_notices::{handoff::start_watch_for_test, tests as peer_tests};

pub(in crate::server::session_context) struct Harness {
    fixture: Fixture,
    stop: tokio::sync::watch::Sender<bool>,
    writer: tokio::task::JoinHandle<()>,
    known: HashSet<String>,
}

impl Harness {
    pub(in crate::server::session_context) async fn new(ids: &[&str]) -> Self {
        let mut fixture = peer_tests::fixture().await;
        for id in ids {
            fixture.add(id, "codex", false).await;
        }
        let (stop, writer) = peer_tests::attach_store_hub(&mut fixture);
        for id in ids {
            fixture.state.hub.set_status(id, Status::Exited, None);
        }
        Self {
            fixture,
            stop,
            writer,
            known: HashSet::new(),
        }
    }

    pub(in crate::server::session_context) fn state(&self) -> &Arc<AppState> {
        &self.fixture.state
    }

    /// A prompt that stays queued, so its watch stays open.
    fn queue_prompt(&self, target: &str, prompt: &str) {
        self.state().hub.submit(
            target,
            "work".into(),
            vec![],
            Some(prompt.into()),
            &RequestCaller::Person,
        );
    }

    pub(in crate::server::session_context) async fn accept(
        &self,
        source: &str,
        destination: &str,
        kept: Option<&str>,
    ) {
        let state = self.state();
        let delivery = Delivery {
            operation: format!("op-{destination}"),
            session_id: destination.into(),
            state: "accepted".into(),
            ..Delivery::default()
        };
        let context = |delivery| Context {
            delivery: Some(delivery),
            ..Context::default()
        };
        save(state, destination, &context(delivery.clone()))
            .await
            .unwrap();
        state
            .hub
            .set_continued_from(destination, Some(source.into()));
        let kept = delivery_kept(delivery, kept);
        save(state, source, &context(kept)).await.unwrap();
        state.hub.refresh_handoffs(Some(source));
    }

    pub(in crate::server::session_context) async fn settle_source(&self, source: &str) {
        let lock = write_lock(source);
        let _guard = lock.lock().await;
        settle_promptly(self.state(), source).await;
    }

    pub(in crate::server::session_context) async fn pass(&mut self) {
        let mut known = std::mem::take(&mut self.known);
        pass(self.state(), &mut known).await;
        self.known = known;
    }

    fn texts(&self, id: &str) -> Vec<String> {
        self.state()
            .hub
            .queue_and_drafts(id, |_| true)
            .unwrap()
            .0
            .into_iter()
            .map(|row| row.text)
            .collect()
    }

    async fn work(&self, id: &str) -> Option<String> {
        let store = self.state().store.as_ref().unwrap();
        session_trash::blocking_work(&store.session_work(id).await.unwrap())
    }

    /// A completion notice as its ledger and queue hold it.
    async fn notice(&self, session: &str, key: &str) {
        crate::server::peer_notices::handoff::notice_for_test(
            self.state(),
            session,
            key,
            &format!("[Matrix] {key} finished"),
        )
        .await;
    }

    fn receipt(&self, id: &str) -> Delivery {
        crate::session_context::read(&self.state().hub, id)
            .unwrap()
            .delivery
            .unwrap()
    }

    pub(in crate::server::session_context) async fn finish(self) {
        self.stop.send(true).unwrap();
        self.writer.await.unwrap();
    }
}

fn delivery_kept(delivery: Delivery, kept: Option<&str>) -> Delivery {
    Delivery {
        source_kept: kept.map(str::to_owned),
        ..delivery
    }
}

fn owner() -> ProductPrincipal {
    ProductPrincipal {
        user_id: OWNER_ID.into(),
        username: "owner".into(),
        role: crate::admin::AdminRole::Owner,
    }
}

#[tokio::test]
async fn a_replace_takes_watches_notices_and_wakeup_along_and_leaves_one_session() {
    let mut test = Harness::new(&["old", "new", "child"]).await;
    let state = test.state().clone();
    state.hub.set_setting(
        "delegation_task:child".into(),
        serde_json::json!({"planner":"old", "task_id":"t1"}),
    );
    state.hub.refresh_session_sidebar_meta("child");
    test.queue_prompt("child", "brief");
    start_watch_for_test(&state, "old", "child", "brief").await;
    test.notice("old", "earlier").await;
    test.notice("old", "later").await;
    assert_eq!(
        test.work("old").await.as_deref(),
        Some("1 session it is still waiting for and 2 completion notices it has not read")
    );
    test.accept("old", "new", Some(MOVING)).await;
    let child = || state.hub.session_info("child").unwrap().meta;
    assert_eq!(
        child().sidebar_parent_id.as_deref(),
        Some("new"),
        "children follow the work before the original leaves"
    );

    test.settle_source("old").await;
    assert!(
        state.hub.session_is_trashed("old"),
        "{:?}",
        test.receipt("old")
    );
    assert!(test.receipt("old").source_trashed);
    assert_eq!(test.receipt("old").source_kept, None);
    assert!(!state.hub.session_is_trashed("child"));
    let relayed = test.texts("new");
    assert_eq!(relayed.len(), 2);
    assert!(relayed[0].contains("(old)") && relayed[0].ends_with("earlier finished"));
    assert!(relayed[1].ends_with("later finished"));
    assert!(test.texts("old").is_empty());
    assert!(state.peer_watches.has_open_watch_for_sender("new"));
    assert!(!state.peer_watches.has_open_watch_for_sender("old"));
    assert_eq!(test.work("old").await, None);
    assert_eq!(
        test.work("new").await.as_deref(),
        Some("1 session it is still waiting for and 2 completion notices it has not read")
    );
    assert!(
        state
            .hub
            .session_info("new")
            .unwrap()
            .meta
            .awaiting
            .is_some()
    );

    // The child's result reaches the session that took over.
    state.hub.remove_queued_by_cmid("child", "brief");
    tokio::time::timeout(Duration::from_secs(20), async {
        while test.texts("new").len() < 3 {
            tokio::time::sleep(PROMPT_POLL).await;
        }
    })
    .await
    .expect("the moved watch reports to the new session");

    // Undo: a restored original is history again and is not trashed twice.
    crate::server::session_trash::restore(&state, &owner(), &[], &["old".into()]).unwrap();
    state.store.as_ref().unwrap();
    test.pass().await;
    assert!(!state.hub.session_is_trashed("old"));
    assert_eq!(test.texts("new").len(), 3);
    drop(state);
    test.finish().await;
}

#[tokio::test]
async fn work_that_cannot_move_keeps_the_original_until_it_ends() {
    let mut test = Harness::new(&["old", "new", "boss"]).await;
    let state = test.state().clone();
    test.queue_prompt("old", "for-boss");
    start_watch_for_test(&state, "boss", "old", "for-boss").await;
    test.accept("old", "new", Some(MOVING)).await;
    test.settle_source("old").await;
    assert!(!state.hub.session_is_trashed("old"));
    assert_eq!(
        test.receipt("old").source_kept.as_deref(),
        Some("It still has 1 session waiting for its result.")
    );
    let revision = || {
        crate::session_context::read(&state.hub, "old")
            .unwrap()
            .revision
    };
    let recorded = revision();
    test.pass().await;
    assert_eq!(revision(), recorded, "an unchanged reason is not rewritten");

    state.hub.remove_queued_by_cmid("old", "for-boss");
    tokio::time::timeout(Duration::from_secs(20), async {
        while state.peer_watches.has_open_watch_for_sender("boss")
            || test.work("old").await.is_some()
        {
            tokio::time::sleep(PROMPT_POLL).await;
        }
    })
    .await
    .unwrap();
    test.pass().await;
    assert!(
        state.hub.session_is_trashed("old"),
        "retired without a retry by hand"
    );
    drop(state);
    test.finish().await;
}

#[tokio::test]
async fn continuing_here_or_an_older_receipt_is_never_retired() {
    let mut test = Harness::new(&["a", "b", "c", "d"]).await;
    let state = test.state().clone();
    // Accepted before the settlement existed: work moves, the session stays.
    test.notice("a", "waiting").await;
    test.accept("a", "b", None).await;
    test.pass().await;
    assert!(!state.hub.session_is_trashed("a"));
    assert_eq!(test.texts("b").len(), 1);
    // The owner keeps working in the original: its notices stay there.
    test.accept("c", "d", Some(MOVING)).await;
    state.hub.set_handoff_resumed("c", true);
    test.notice("c", "mine").await;
    test.pass().await;
    assert!(!state.hub.session_is_trashed("c"));
    assert_eq!(test.texts("c").len(), 1);
    assert!(test.texts("d").is_empty());
    drop(state);
    test.finish().await;
}

#[tokio::test]
async fn trash_moves_replaced_work_first_and_names_what_blocks_other_sessions() {
    let mut test = Harness::new(&["old", "new", "child", "plain"]).await;
    let state = test.state().clone();
    for prompt in ["one", "two"] {
        test.queue_prompt("child", prompt);
    }
    start_watch_for_test(&state, "plain", "child", "two").await;
    let trash = |id: &str| {
        let (state, ids) = (state.clone(), vec![id.to_owned()]);
        async move { session_trash::trash(&state, &owner(), &[], &ids).await }
    };
    let refused = trash("plain").await.unwrap_err();
    assert!(
        refused.contains("still has 1 session it is still waiting for"),
        "{refused}"
    );

    start_watch_for_test(&state, "old", "child", "one").await;
    test.notice("old", "unread").await;
    test.accept("old", "new", None).await;
    trash("old").await.unwrap();
    assert!(state.hub.session_is_trashed("old"));
    assert!(!state.hub.session_is_trashed("child"));
    assert!(state.peer_watches.has_open_watch_for_sender("new"));
    assert_eq!(test.texts("new").len(), 1);
    test.pass().await;
    drop(state);
    test.finish().await;
}

#[tokio::test]
async fn cancelling_returns_the_work_that_followed_the_switch() {
    let test = Harness::new(&["old", "new", "child"]).await;
    let state = test.state().clone();
    test.queue_prompt("child", "brief");
    start_watch_for_test(&state, "old", "child", "brief").await;
    test.notice("old", "unread").await;
    test.accept("old", "new", Some(MOVING)).await;
    let mut target = crate::session_context::read(&state.hub, "new").unwrap();
    target.injection = Some(Injection {
        cmid: "context-op-new".into(),
        sources: vec![],
        follows_first_prompt: true,
    });
    save(&state, "new", &target).await.unwrap();
    state.hub.submit_context(
        "new",
        "first message".into(),
        vec![],
        "context-op-new".into(),
        &RequestCaller::Person,
    );
    test.settle_source("old").await;
    assert!(state.hub.session_is_trashed("old"));
    assert_eq!(test.texts("new").len(), 2);

    let auth = AuthenticatedProductRequest {
        principal: owner(),
        cookie_session: None,
        device_identity: None,
        permissions: state.hub.observe_product_permissions("owner"),
        caller: RequestCaller::Person,
    };
    let response = cancel::cancel(
        State(state.clone()),
        Extension(auth),
        Path("new".into()),
        Json(cancel::CancelRequest {
            operation: "op-new".into(),
        }),
    )
    .await;
    assert_eq!(response.status(), StatusCode::OK);
    assert!(!state.hub.session_is_trashed("old"));
    assert!(
        state.hub.session_is_trashed("new"),
        "{:?}",
        test.receipt("new")
    );
    assert!(state.peer_watches.has_open_watch_for_sender("old"));
    let returned = test.texts("old");
    assert_eq!(returned.len(), 1, "{returned:?}");
    assert!(returned[0].ends_with("unread finished"));
    assert_eq!(state.hub.handoff_successor("old"), None);
    drop(state);
    test.finish().await;
}

#[tokio::test]
async fn a_crash_between_the_relay_and_its_settlement_delivers_once() {
    let mut test = Harness::new(&["old", "new"]).await;
    let state = test.state().clone();
    test.notice("old", "unread").await;
    test.accept("old", "new", None).await;
    test.pass().await;
    assert_eq!(test.texts("new").len(), 1);
    // The relay committed, but the original's settlement did not.
    state
        .store
        .as_ref()
        .unwrap()
        .execute_for_test(
            "UPDATE peer_notices SET state='enqueued', reason=NULL WHERE parent_session_id='old'",
        )
        .await
        .unwrap();
    test.notice("old", "unread").await;
    assert_eq!(test.texts("old").len(), 1);
    test.pass().await;
    assert!(test.texts("old").is_empty());
    assert_eq!(test.texts("new").len(), 1);
    assert_eq!(test.work("old").await, None);
    drop(state);
    test.finish().await;
}
