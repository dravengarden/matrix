use super::*;
use crate::server::agents::tests_support::deny_parent;

#[tokio::test]
async fn a_swarm_worker_of_a_denied_account_is_refused_with_the_typed_code() {
    let fixture = crate::server::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let (_, parent) = deny_parent(state, "swarm-parent").await;
    let meta = state.hub.session_info(&parent).unwrap().meta;
    let refused = SwarmError::check_account(state, &meta).await.unwrap_err();
    assert_eq!(refused.code, "agent_initiated_use_denied");
}
