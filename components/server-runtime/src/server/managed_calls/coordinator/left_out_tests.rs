use super::*;
use crate::core::SessionMark;

const CHILD: &str = "child-of-parent";

/// A parent that the start left out is not gone, so its child stays.
#[tokio::test]
async fn a_child_goes_only_when_its_parent_is_really_gone() {
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let mut child = crate::store::fixtures::session(CHILD);
    child.status = crate::core::Status::Exited;
    let binding = crate::execution_environment::ManagedChildV1 {
        schema: 1,
        phase: "managed_child".into(),
        session_id: CHILD.into(),
        parent_session_id: "parent-that-left".into(),
        machine_id: "host-a".into(),
        workspace_id: "project".into(),
        cwd: "/tmp".into(),
        profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
    };
    let record = serde_json::to_value(&binding).unwrap();
    child.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
        record,
    ));
    assert!(state.hub.project_persisted_session(child));
    // Without its Machine the child is not closed, and the attempt is noted.
    let given_up = async || {
        reap_expired_children(state).await;
        assert!(state.hub.session_info(CHILD).is_some());
        state.managed_calls.retiring.lock().contains(CHILD)
    };
    let mark = SessionMark::Unavailable("no ledger".into());
    state.hub.leave_out("parent-that-left", None, mark);
    assert!(!given_up().await);
    state.hub.admit_left_out(["parent-that-left"]);
    assert!(given_up().await);
    state.managed_calls.retiring.lock().clear();
    state.hub.hold_every_session("no ledger".into());
    assert!(!given_up().await);
}
