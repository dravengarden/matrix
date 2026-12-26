use super::*;

#[tokio::test]
async fn malformed_command_replies_only_to_sender() {
    let fixture = super::super::peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let principal = ProductPrincipal {
        user_id: "viewer".into(),
        username: "viewer".into(),
        role: crate::admin::AdminRole::Owner,
    };
    let mut other = state.hub.subscribe();
    dispatch_ws_command(
        state,
        &principal,
        &crate::prompt_origin::RequestCaller::Person,
        "{",
        &mut HashMap::new(),
    )
    .await;
    while let Ok(frame) = other.try_recv() {
        assert!(!matches!(frame.outbound(), Outbound::Error { .. }));
    }
}
