use super::*;

pub(super) async fn dispatch_ws_command(
    state: &Arc<AppState>,
    principal: &ProductPrincipal,
    caller: &crate::prompt_origin::RequestCaller,
    text: &str,
    command: serde_json::Result<Inbound>,
    held: &mut HashMap<String, (String, u64)>,
    errors: &tokio::sync::mpsc::Sender<String>,
) {
    let command_trace = Observability::begin_command_trace(text);
    let accepted = match command {
        Ok(cmd) => {
            handle_decoded_command(state, principal, caller, cmd, held, command_trace.as_ref())
                .await
        }
        Err(error) => {
            tracing::warn!(%error, "bad inbound command");
            // Backpressure only this connection. Never fall back to the shared stream.
            let _ = errors.send(format!("bad inbound command: {error}")).await;
            false
        }
    };
    if let Some(trace) = command_trace {
        state
            .observability
            .finish_command_trace(&principal.user_id, trace, accepted);
    }
}
