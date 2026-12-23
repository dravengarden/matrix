use super::*;
use crate::remote_runtime::RemoteRuntime;
use crate::server::capability_exposure::test_support::Fixture;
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
