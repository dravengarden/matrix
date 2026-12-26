//! Retire only unused delegated/spawned shells, after their parent has
//! superseded them or consumed the initial failure notice.
use super::*;

async fn parent_moved_on(state: &AppState, candidate: &crate::core::StartupFailureCleanup) -> bool {
    let Some(cmid) = candidate.notice_cmid.as_deref() else {
        // Superseding creation or a confirmed inline result.
        return true;
    };
    if let Some(consumed) = state
        .hub
        .startup_notice_consumed(&candidate.parent_id, cmid)
    {
        return consumed;
    }
    let Some(store) = &state.store else {
        return false;
    };
    // The ordinary Trash barrier will fence live writes before committing.
    // This lookup is only for an armed notice outside the retained parent
    // tail, not a startup-time scan of session history.
    match store
        .startup_notice_consumed(&candidate.parent_id, cmid)
        .await
    {
        Ok(consumed) => consumed,
        Err(error) => {
            tracing::warn!(%error, session = %candidate.session_id, "failed-launch cleanup evidence unavailable");
            false
        }
    }
}

pub(super) async fn retained(state: &AppState) -> usize {
    let mut kept = 0;
    for candidate in state.hub.startup_failure_cleanup_candidates(None) {
        if state
            .hub
            .session_info(&candidate.session_id)
            .is_some_and(|info| info.queue_count > 0)
            && !state.supervisor.has_live_worker(&candidate.session_id)
            && !state
                .hub
                .session_runtime_reconciliation_pending(&candidate.session_id)
            && parent_moved_on(state, &candidate).await
        {
            kept += 1;
        }
    }
    kept
}

pub(in crate::server) async fn reap_startup_failures(state: &AppState, parent: Option<&str>) {
    for candidate in state.hub.startup_failure_cleanup_candidates(parent) {
        if *state.shutdown.borrow() {
            return;
        }
        // Reservation checks the queue again under the sessions lock.
        if state
            .hub
            .session_info(&candidate.session_id)
            .is_some_and(|info| info.queue_count > 0)
            || state.supervisor.has_live_worker(&candidate.session_id)
            || state
                .hub
                .session_runtime_reconciliation_pending(&candidate.session_id)
            || !parent_moved_on(state, &candidate).await
        {
            continue;
        }
        let actor = FolderActor {
            user_id: candidate.owner_user_id,
            sees_all: false,
        };
        // Serialize with acknowledged draft/notice/prompt commits. The Hub
        // reservation rechecks the live history, queue, drafts and pin state
        // atomically; the SQL check fences the durable snapshot as well.
        let _pending = state.hub.pending_commit_lock(&candidate.session_id).await;
        match move_to_trash(
            state,
            &actor,
            &[],
            std::slice::from_ref(&candidate.session_id),
            wall_ms(),
            TrashMode::StartupFailure(candidate.next_seq),
        )
        .await
        {
            Ok(trashed) if !trashed.sessions.is_empty() => {
                tracing::info!(session = %candidate.session_id, parent = %candidate.parent_id,
                    "auto-trashed unused failed launch (initial queue retained for Restore)");
            }
            Ok(_) => {}
            Err(error) => {
                tracing::debug!(session = %candidate.session_id, %error, "failed-launch cleanup deferred")
            }
        }
    }
}
