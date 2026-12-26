use super::super::{launch_when_free, observe};
use super::*;
use crate::remote_runtime::RemoteRuntime;
use crate::server::capability_exposure::test_support::Fixture;
use crate::server::managed_calls::runner::lost_prompt::tests::late;
use crate::server::managed_calls::waiting_for::tests::Reviews;
use crate::server::peer_notices::tests::{fixture, worker};
use serde_json::json;

async fn child(status: Status, detail: Option<&str>) -> Fixture {
    let fixture = fixture().await;
    fixture.add("child", "codex", false).await;
    let state = &fixture.state;
    let runtime = RemoteRuntime::for_test(state.hub.clone(), vec![worker("child", "starting")]);
    runtime.connect_for_test();
    state.runtime_router.install("workshop".into(), runtime);
    state
        .hub
        .set_status("child", status, detail.map(str::to_owned));
    fixture
}

fn release(fixture: &Fixture, conversation: &serde_json::Value) {
    let request = json!({"schema": 1, "request_id": "request", "purpose": "analysis",
        "instruction": "check", "context": {"scope": "current-worktree"},
        "access": "read-only", "conversation": conversation});
    let request = Request::parse(request.to_string().as_bytes()).unwrap();
    let record: Record = serde_json::from_value(json!({
        "schema": 1, "call_id": "call", "request_id": "request", "request_digest": "digest",
        "provider": "codex", "purpose": "analysis", "access": "read-only", "labels": {},
        "placement": {"service_id": "s", "parent_session_id": "parent", "parent_revision": "r",
            "machine_id": "workshop", "workspace_id": "w", "cwd": "/workspace"},
        "child_session_id": "child", "state": "starting", "revision": 2,
        "created_at_ms": 1, "updated_at_ms": 1
    }))
    .unwrap();
    release_refused_child(&fixture.state, &record, &request);
}

fn status(fixture: &Fixture) -> Option<Status> {
    fixture.state.hub.status("child")
}

#[tokio::test]
async fn a_child_whose_call_ended_does_not_stay_starting() {
    let fixture = child(Status::Starting, None).await;
    release(&fixture, &json!({"mode": "fresh"}));
    assert_eq!(status(&fixture), Some(Status::Exited));
}

#[tokio::test]
async fn a_child_that_crashed_keeps_its_reason() {
    let fixture = child(Status::Crashed, Some("containment_unavailable")).await;
    release(&fixture, &json!({"mode": "fresh"}));
    assert_eq!(status(&fixture), Some(Status::Crashed));
    let detail = fixture.state.hub.latest_crash_detail("child");
    assert_eq!(detail.as_deref(), Some("containment_unavailable"));
}

#[tokio::test]
async fn a_continued_conversation_is_not_declared_stopped() {
    let fixture = child(Status::Starting, None).await;
    release(
        &fixture,
        &json!({"mode": "continue", "child_session_id": "child"}),
    );
    assert_eq!(status(&fixture), Some(Status::Starting));
}

impl Reviews {
    /// The state of a child, and whether `reason` was said about it.
    fn child(&self, id: &str, reason: &str) -> (Option<Status>, bool) {
        let hub = &self.fixture.state.hub;
        let said = hub.newest_in_retained_log(id, |log| {
            let mut rows = log.iter();
            rows.find(|row| json!(row).to_string().contains(reason))
                .map(|row| row.seq)
        });
        let said = said.is_some_and(|scan| scan.newest_match.is_some());
        (hub.status(id), said)
    }

    /// Carry a call on until it is over.
    async fn follow(&self, call: &str) -> State {
        let state = &self.fixture.state;
        let store = state.store.as_ref().unwrap();
        for _ in 0..4 {
            let call = store.managed_call("parent", call).await;
            let call = call.unwrap().unwrap();
            match call.state {
                State::Starting => launch_when_free(state, store, &call).await,
                State::Stopping => observe(state, store, &call, &mut late()).await,
                over => return over,
            };
        }
        panic!("the call does not end");
    }

    async fn cancel(&self, call: &Record) -> State {
        let store = self.fixture.state.store.as_ref().unwrap();
        let mut next = call.clone();
        next.cancel_requested_at_ms = Some(next.updated_at_ms);
        next.revision += 1;
        let asked = store.advance_managed_call(call, &next).await;
        assert!(asked.unwrap());
        self.follow(&call.call_id).await
    }
}

#[tokio::test]
async fn the_child_of_a_review_that_another_one_answered_does_not_stay_starting() {
    let reviews = Reviews::new().await;
    let hub = &reviews.fixture.state.hub;
    hub.set_status("child", Status::Starting, None);
    reviews.end_original().await;
    assert_eq!(reviews.follow("waiting").await, State::Failed);
    let settled = (Some(Status::Exited), true);
    assert_eq!(reviews.child("child", ANSWERED), settled);
}

#[tokio::test]
async fn the_child_of_a_review_cancelled_while_it_waited_does_not_stay_starting() {
    let reviews = Reviews::new().await;
    let hub = &reviews.fixture.state.hub;
    hub.set_status("child", Status::Starting, None);
    assert_eq!(reviews.cancel(&reviews.waiting).await, State::Cancelled);
    let settled = (Some(Status::Exited), true);
    assert_eq!(reviews.child("child", CANCELLED), settled);
}

/// Its own worker may have been asked for, so its end is said only where the
/// Machine shows that there is none.
#[tokio::test]
async fn a_cancelled_call_declares_no_unknown_worker_stopped() {
    for (machine, workers, known) in [
        ("local", vec![], true),
        ("local", vec![worker("source-child", "starting")], false),
        ("away", vec![], false),
    ] {
        let reviews = Reviews::new().await;
        let state = &reviews.fixture.state;
        let mut meta = state.hub.session_info("child").unwrap().meta;
        meta.id = "source-child".into();
        meta.status = Status::Starting;
        let store = state.store.as_ref().unwrap();
        store.insert_session(&meta).await.unwrap();
        meta.machine_id = machine.into();
        assert!(state.hub.project_persisted_session(meta));
        if machine == "local" {
            let runtime = RemoteRuntime::for_test(state.hub.clone(), workers);
            runtime.connect_for_test();
            state.runtime_router.install(machine.into(), runtime);
        }
        state.hub.set_status("source-child", Status::Starting, None);
        assert_eq!(reviews.cancel(&reviews.original).await, State::Cancelled);
        let status = if known {
            Status::Exited
        } else {
            Status::Starting
        };
        let (is, said) = reviews.child("source-child", RELEASED);
        assert_eq!((is, said), (Some(status), known), "{machine}");
    }
}
