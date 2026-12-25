use super::{AppState, Inbound, ProductPrincipal, session_id_from_sync_state};

pub fn is_submit(command: &serde_json::Result<Inbound>) -> bool {
    matches!(command, Ok(Inbound::Submit { .. }))
}

/// The session a command addresses, for refusal and error attribution.
pub fn command_session_id(cmd: &Inbound) -> Option<String> {
    match cmd {
        Inbound::Prompt { session_id, .. }
        | Inbound::Cancel { session_id }
        | Inbound::BtwAsk { session_id, .. }
        | Inbound::BtwCancel { session_id, .. }
        | Inbound::BtwDiscard { session_id, .. }
        | Inbound::CancelSubagent { session_id, .. }
        | Inbound::WatchSessionTaskOutput { session_id, .. }
        | Inbound::CancelSubmitted { session_id, .. }
        | Inbound::Permission { session_id, .. }
        | Inbound::DeleteSession { session_id }
        | Inbound::RenameSession { session_id, .. }
        | Inbound::SetSessionAutoResume { session_id, .. }
        | Inbound::SetPaused { session_id, .. }
        | Inbound::ResumeTurn { session_id }
        | Inbound::RetryTurn { session_id }
        | Inbound::SetConfigOption { session_id, .. }
        | Inbound::OpenSession { session_id }
        | Inbound::ResetSession { session_id }
        | Inbound::Submit { session_id, .. }
        | Inbound::RemoveQueued { session_id, .. }
        | Inbound::EditQueued { session_id, .. }
        | Inbound::ClearQueue { session_id }
        | Inbound::RequestSendQueued { session_id, .. }
        | Inbound::ForcePushQueued { session_id, .. }
        | Inbound::QueuedToDraft { session_id, .. }
        | Inbound::SetQueueEditing { session_id, .. }
        | Inbound::AddDraft { session_id, .. }
        | Inbound::EditDraft { session_id, .. }
        | Inbound::RemoveDraft { session_id, .. }
        | Inbound::ClearDrafts { session_id }
        | Inbound::ActivateDraft { session_id, .. }
        | Inbound::ActivateAllDrafts { session_id }
        | Inbound::MoveDraft { session_id, .. }
        | Inbound::ScheduleDraft { session_id, .. }
        | Inbound::UnscheduleDraft { session_id, .. }
        | Inbound::ReorderQueue { session_id, .. }
        | Inbound::ReorderDrafts { session_id, .. } => Some(session_id.clone()),
        // Sync mutations are state-scoped (title/order), not session-scoped — a
        // failure surfaces as a daemon-level error (None).
        Inbound::AuthActivity
        | Inbound::ConnectionProbe { .. }
        | Inbound::NewSession { .. }
        | Inbound::ReorderSessions { .. }
        | Inbound::Sync { .. }
        | Inbound::TrashItems { .. }
        | Inbound::RestoreItems { .. }
        | Inbound::PurgeItems { .. }
        | Inbound::SetSetting { .. } => None,
    }
}

pub(super) async fn ensure_command_tail(
    state: &AppState,
    principal: &ProductPrincipal,
    cmd: &Inbound,
    primary: Option<&str>,
) -> anyhow::Result<()> {
    if let Some(id) = primary {
        state.hub.ensure_resident(id, "websocket_command").await?;
    }
    if let Inbound::MoveDraft { to_session, .. } = cmd {
        state
            .hub
            .ensure_resident(to_session, "websocket_command")
            .await?;
    }
    if let Inbound::Sync { state: scope, .. } = cmd
        && let Some(id) = session_id_from_sync_state(scope)
        && state
            .hub
            .session_info(id)
            .is_some_and(|info| principal.can_mutate(info.meta.owner_user_id.as_deref()))
    {
        state.hub.ensure_resident(id, "websocket_command").await?;
    }
    Ok(())
}
