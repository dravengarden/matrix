//! The permanent deletion of a session that is with its actor. The Hub deletes
//! what it has, so the session comes back first. If it cannot come, nothing of
//! it is deleted on either side. What its notices still have for the session that
//! replaced it leaves before the deletion too. One in the Trash stays there with the reason,
//! and every round of the Trash tries again, also after a restart.
use std::sync::Arc;

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    model::settings_keys::SESSION_WAITING_DELETION_PREFIX as KEY,
    server::{
        AppState, background_commands::leased, peer_notices::leased as watches,
        session_context::passing, session_trash,
    },
};

/// Somebody asked for it, or the time in the Trash is over.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Waiting {
    /// It counts only for this time in the Trash, not after a restore.
    pub trashed_at_ms: i64,
    /// Why it has not happened yet.
    pub reason: Option<String>,
    /// Older requests could have come from automatic retention. Never infer intent.
    #[serde(default)]
    pub authorized: bool,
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

/// Whether one of these is with its actor, or its notices may still have something
/// for the session that replaced it.
pub fn is_early(state: &AppState, members: &[String]) -> bool {
    let with_actors = members.iter().any(|id| state.hub.is_actor_session(id));
    with_actors || passing::must_drain(state, members)
}

/// Whether something has to happen before these sessions can be deleted. Then the
/// deletion of `root`, with all of them, goes on by itself.
pub fn waits(state: &Arc<AppState>, root: &str, members: &[String]) -> bool {
    let waits = is_early(state, members);
    if waits {
        let at = trashed_at_ms(state, root);
        if let Some(trashed_at_ms) = at {
            note(state, root, trashed_at_ms, None);
        }
        let (state, root, members) = (Arc::clone(state), root.to_owned(), members.to_vec());
        tokio::spawn(async move { run(&state, &root, &members, at).await });
    }
    waits
}

fn note(state: &AppState, root: &str, trashed_at_ms: i64, reason: Option<String>) {
    let waiting = Waiting {
        authorized: true,
        trashed_at_ms,
        reason,
    };
    if let Ok(value) = serde_json::to_value(waiting) {
        state.hub.set_setting(key(root), value);
    }
}

async fn run(state: &Arc<AppState>, root: &str, members: &[String], at: Option<i64>) {
    if !is_still_there(state, root, at) {
        return;
    }
    let ready = async {
        if back(state, root, at, members).await? {
            passing::drain(state, members).await?;
        }
        Ok(())
    };
    let done = match ready.await {
        // It may have been restored meanwhile, and then it stays.
        Ok(()) if is_still_there(state, root, at) => {
            let done = session_trash::delete_returned(state, root, at);
            passing::purged(state, members);
            done
        }
        Ok(()) => return passing::purged(state, members),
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
        None => "This session was not deleted.",
    };
    state
        .hub
        .broadcast_error(Some(root.to_owned()), format!("{told} ({reason})"));
}

/// Nobody has restored or deleted it since `at`.
fn is_still_there(state: &AppState, root: &str, at: Option<i64>) -> bool {
    state.hub.session_info(root).is_some() && trashed_at_ms(state, root) == at
}

/// Whether the deletion of `root` goes on. Not when somebody has restored it.
pub(in crate::server) async fn back(
    state: &Arc<AppState>,
    root: &str,
    at: Option<i64>,
    members: &[String],
) -> Result<bool, String> {
    if !members.iter().any(|id| state.hub.is_actor_session(id)) {
        return Ok(true);
    }
    let returns = state.session_maintenance.returns.get();
    let returns = returns.ok_or("the actors of sessions do not run")?;
    for member in members {
        let said = |error: anyhow::Error| format!("{error:#}");
        let mut reasons = returns.give_back(state, member).await.map_err(said)?;
        // Only when nothing else keeps it, so that a refused deletion stops nothing.
        let work = |reason: &String| {
            matches!(
                reason.as_str(),
                "work" | "watch" | "notice" | "pending_approval"
            )
        };
        if !reasons.is_empty() && reasons.iter().all(work) {
            // The return can take a while, and the owner may want to keep it now.
            if !is_still_there(state, root, at) {
                return Ok(false);
            }
            watches::give_up(state, member).await.map_err(said)?;
            leased::give_up(state, member).await.map_err(said)?;
            reasons = returns.give_back(state, member).await.map_err(said)?;
        }
        if !reasons.is_empty() {
            return Err(reasons.join(", "));
        }
    }
    Ok(true)
}

/// A round of the Trash.
pub fn retry(state: &Arc<AppState>) {
    for (session, waiting) in waiting(state) {
        if !waiting.authorized || state.hub.is_left_out(&session) {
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
