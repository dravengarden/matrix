//! Addressed refusal receipts for service-scoped sync mutations.

use super::{AppState, CommandOutcome, ProductPrincipal, apply_inbound_sync};

/// Renames use the existing state-sync mutation/patch API. An addressed
/// refusal retires only that mutation (not a peer's optimistic edit).
pub(super) fn apply_inbound_sync_with_refusal(
    state: &AppState,
    principal: &ProductPrincipal,
    sync_state: &str,
    id: String,
    name: &str,
    args: &serde_json::Value,
) -> Result<(), String> {
    // A lost order takes no new one, however often a client sends it.
    let refusable = match sync_state {
        "title" | "folders" => name == "rename",
        "order" | "workspace-order" => name == "reorder" && state.hub.orders_are_lost(),
        _ => false,
    };
    let receipt = refusable.then(|| id.clone());
    let result = apply_inbound_sync(state, principal, sync_state, id, name, args);
    if let (Some(id), Err(refusal)) = (receipt, &result) {
        // Service-scoped, so no session id applies. Old clients still receive
        // Error through report_ws_result.
        state
            .hub
            .command_result("", &id, CommandOutcome::Rejected, refusal);
    }
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::Outbound;
    use crate::server::capability_exposure::test_support::OWNER_ID;

    #[tokio::test]
    async fn a_refused_order_is_answered_to_the_client_that_sent_it() {
        let fixture = crate::server::peer_notices::tests::document_fixture().await;
        let state = &fixture.state;
        let person = ProductPrincipal {
            user_id: OWNER_ID.to_owned(),
            username: "owner".to_owned(),
            role: crate::admin::AdminRole::Owner,
        };
        let send = |sync_state: &str, id: &str| {
            let args = serde_json::json!({"order": []});
            let id = id.to_owned();
            apply_inbound_sync_with_refusal(state, &person, sync_state, id, "reorder", &args)
        };
        for sync_state in ["order", "workspace-order"] {
            send(sync_state, "before").unwrap();
        }
        state.hub.lose_orders("no ledger".into());
        let mut events = state.hub.subscribe();
        for sync_state in ["order", "workspace-order"] {
            let refused = send(sync_state, sync_state).unwrap_err();
            let mut answers = Vec::new();
            while let Ok(frame) = events.try_recv() {
                match frame.outbound() {
                    Outbound::CommandResult {
                        session_id,
                        cmid,
                        outcome: CommandOutcome::Rejected,
                        message,
                    } => answers.push((session_id.clone(), cmid.clone(), message.clone())),
                    Outbound::SyncPatch { state, .. } => panic!("{state} changed"),
                    _ => {}
                }
            }
            assert_eq!(answers, [(String::new(), sync_state.to_owned(), refused)]);
        }
    }
}
