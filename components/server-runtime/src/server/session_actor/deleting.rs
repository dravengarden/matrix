//! The permanent deletion of a session that is with its actor. The Hub deletes
//! what it has, so the session comes back first. If it cannot come, nothing of
//! it is deleted on either side. One in the Trash stays there with the reason,
//! and every round of the Trash tries again, also after a restart.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    model::settings_keys::SESSION_WAITING_DELETION_PREFIX as KEY,
    server::{AppState, background_commands::leased, session_trash},
};

/// Somebody asked for it, or the time in the Trash is over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// It counts only for this time in the Trash, not after a restore.
    pub trashed_at_ms: i64,
    /// Why it has not happened yet.
    pub reason: Option<String>,
}

fn key(session: &str) -> String {
    format!("{KEY}{session}")
}

fn trashed_at_ms(state: &AppState, session: &str) -> Option<i64> {
    state.hub.session_info(session)?.meta.trashed_at_ms
}

/// The deletions that wait, for the operator.
#[must_use]
pub fn waiting(state: &AppState) -> Vec<(String, Waiting)> {
    let settings = state.hub.settings_with_prefix(KEY).into_iter();
    let read =
        |(session, value): (String, Value)| Some((session, serde_json::from_value(value).ok()?));
    settings.filter_map(read).collect()
}

/// Whether one of these sessions has to come back first. Then the deletion of
/// `root`, with all of them, goes on by itself.
pub fn comes_back_first(state: &Arc<AppState>, root: &str, members: &[String]) -> bool {
    let with_actors = members.iter().any(|id| state.hub.is_actor_session(id));
    if with_actors {
        if let Some(trashed_at_ms) = trashed_at_ms(state, root) {
            note(state, root, trashed_at_ms, None);
        }
        let (state, root, members) = (Arc::clone(state), root.to_owned(), members.to_vec());
        tokio::spawn(async move { run(&state, &root, &members).await });
    }
    with_actors
}

fn note(state: &AppState, root: &str, trashed_at_ms: i64, reason: Option<String>) {
    let waiting = Waiting {
        trashed_at_ms,
        reason,
    };
    if let Ok(value) = serde_json::to_value(waiting) {
        state.hub.set_setting(key(root), value);
    }
}

async fn run(state: &Arc<AppState>, root: &str, members: &[String]) {
    let at = trashed_at_ms(state, root);
    let done = match back(state, members).await {
        // It may have been restored meanwhile, and then it stays.
        Ok(()) if state.hub.session_info(root).is_some() && trashed_at_ms(state, root) == at => {
            session_trash::delete_returned(state, root, at)
        }
        Ok(()) => return,
        Err(reason) => Err(reason),
    };
    let Err(reason) = done else {
        tracing::info!(
            session = root,
            "deleted a session that came back from its actor"
        );
        return;
    };
    tracing::warn!(
        session = root,
        reason,
        "a deletion waits for the return of the session"
    );
    if let Some(at) = at {
        note(state, root, at, Some(reason.clone()));
    }
    let told = match at {
        Some(_) => "This session stays in the Trash for now, and Matrix tries again to delete it.",
        None => "This session was not deleted. Nothing was changed.",
    };
    state
        .hub
        .broadcast_error(Some(root.to_owned()), format!("{told} ({reason})"));
}

async fn back(state: &Arc<AppState>, members: &[String]) -> Result<(), String> {
    let returns = state.session_maintenance.returns.get();
    let returns = returns.ok_or("the actors of sessions do not run")?;
    for member in members {
        let said = |error: anyhow::Error| format!("{error:#}");
        let mut reasons = returns.give_back(state, member).await.map_err(said)?;
        // Only when nothing else keeps it, so that a refused deletion stops nothing.
        let work = |reason: &String| matches!(reason.as_str(), "work" | "notice");
        if !reasons.is_empty() && reasons.iter().all(work) {
            leased::give_up(state, member).await.map_err(said)?;
            reasons = returns.give_back(state, member).await.map_err(said)?;
        }
        if !reasons.is_empty() {
            return Err(reasons.join(", "));
        }
    }
    Ok(())
}

/// A round of the Trash.
pub fn retry(state: &Arc<AppState>) {
    for (session, waiting) in waiting(state) {
        if state.hub.is_left_out(&session) {
            continue; // Its reason is shown with it.
        }
        if trashed_at_ms(state, &session) == Some(waiting.trashed_at_ms) {
            if let Err(error) =
                session_trash::delete_returned(state, &session, Some(waiting.trashed_at_ms))
            {
                note(state, &session, waiting.trashed_at_ms, Some(error));
            }
        } else {
            state.hub.set_setting(key(&session), Value::Null);
        }
    }
}
