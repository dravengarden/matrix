use super::{AppState, ForkPoint, MAX_MESSAGE_ID_BYTES, SessionInfo, SessionMeta, Status};

pub(in crate::server) fn admit_point(
    hub: &crate::core::Hub,
    info: &SessionInfo,
    message_id: Option<&str>,
) -> Result<(), String> {
    if info.meta.status != Status::Exited && hub.worker_pins(&info.meta.id) != Some(0) {
        return Err("Wait until the worker's background tasks finish before forking".into());
    }
    let Some(message_id) = message_id else {
        if info.queue_count > 0
            || hub.session_has_in_flight_prompt(&info.meta.id)
            || matches!(info.meta.status, Status::Busy | Status::Starting)
        {
            return Err(
                "Wait for this agent to finish its turn and queue before forking, or fork from an earlier answer".into(),
            );
        }
        return Ok(());
    };
    if message_id.is_empty() || message_id.len() > MAX_MESSAGE_ID_BYTES {
        return Err("Invalid fork message".into());
    }
    match hub.fork_point(&info.meta.id, message_id) {
        ForkPoint::Completed | ForkPoint::NotLoaded => Ok(()),
        ForkPoint::Running => Err("Wait for this turn to finish before forking from it".into()),
        ForkPoint::NotTurnFinal => Err("Fork from the last answer of a turn".into()),
        ForkPoint::Missing => Err("That message is not in this conversation".into()),
    }
}

pub(super) async fn source_worktree_has_writers(
    state: &AppState,
    meta: &SessionMeta,
) -> Result<bool, String> {
    let Some(store) = &state.store else {
        return Ok(meta.background_tasks > 0);
    };
    let (commands, subagents) = tokio::try_join!(
        store.active_or_unconfirmed_background_commands_for_session(&meta.id),
        store.list_subagent_sessions(&meta.id),
    )
    .map_err(|error| format!("Could not verify background work for the source session: {error}"))?;
    Ok(!commands.is_empty()
        || subagents.iter().any(|child| {
            child.enable_write_tools
                && (child.state.is_active()
                    || child.state == crate::store::subagents::SubagentState::Stopping)
                && (child.workspace_mode == crate::store::subagents::SubagentWorkspaceMode::Share
                    || (!meta.cwd.is_empty()
                        && std::path::Path::new(&child.workspace_path).starts_with(&meta.cwd)))
        }))
}
