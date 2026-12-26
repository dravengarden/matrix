//! What a person sees and does after a restore. Every session is held then, see
//! [`crate::store::session_marks::delivery_hold`], and only this ends it: for the
//! sessions that a person names, or for all, and never by itself. It sends nothing. The
//! queue of each stays paused until a person resumes it.
use serde_json::{Value, json};

use super::*;
use crate::server::send_delivery::release_restored;

const RELEASED: &str = "Nothing was sent. Each released session is paused: look at what waits in \
     it, remove what was sent already, then resume it.";
const OLD_WORKER: &str = "If the page of a session says that its history cannot be read, a worker \
     from before the restore still runs in it. Its prompts wait, also after a resume, until that \
     worker has ended.";
const NONE_LEFT: &str = "No session is held any more. Restart the Controller once, so that timers \
     and unfinished new sessions go on.";

/// Which sessions a person has looked at.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct Release {
    /// The hold that `session-hold` has shown. Any other releases nothing.
    hold: String,
    #[serde(default)]
    sessions: Vec<String>,
    #[serde(default)]
    all: bool,
}

/// `null` for `restore` when no session is held. The calls stay until a person cancels
/// them, also after the release.
async fn seen(store: &Store) -> anyhow::Result<Value> {
    let calls = store.calls_before_a_restore().await?;
    let calls: Vec<_> = calls
        .iter()
        .map(|call| {
            json!({
                "call_id": call.call_id, "session_id": call.child_session_id,
                "provider": call.provider, "state": call.state,
                "created_at_ms": call.created_at_ms,
            })
        })
        .collect();
    Ok(json!({"restore": store.delivery_hold().await?, "calls_that_never_start": calls}))
}

/// Why no session sends anything. This needs no Home.
pub(super) async fn show(State(state): State<Arc<AppState>>) -> Response {
    let Some(store) = &state.store else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let all = async {
        let mut every = store.show_hold().await?;
        let restored = seen(store).await?;
        if let (Some(every), Value::Object(restored)) = (every.as_object_mut(), restored) {
            every.extend(restored);
        }
        Ok(every)
    };
    shown(all.await)
}

/// One after the other. What fails stays held, and the same request can be repeated.
pub(super) async fn release(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<Release>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::NOT_FOUND.into_response();
    };
    let refused = |why: &str| (StatusCode::CONFLICT, why.to_owned()).into_response();
    if request.all != request.sessions.is_empty() {
        return refused("name the sessions, or say all");
    }
    let held = match store.delivery_hold().await {
        Ok(Some(held)) => held,
        Ok(None) => return refused("no session is held after a restore"),
        Err(error) => return refused(&format!("{error:#}")),
    };
    if held.hold.is_none() {
        // Nobody can tell what was restored, and the reason says what helps.
        return refused(&held.reason);
    }
    if held.hold.as_ref() != Some(&request.hold) {
        return refused("this is not the hold that is there now, look at it again");
    }
    let sessions = if request.all {
        held.sessions
    } else {
        request.sessions
    };
    let by = json!(grant.actor());
    let (mut released, mut failed) = (Vec::new(), Vec::new());
    for session in sessions {
        match release_restored(&state, &session, &request.hold, &by).await {
            Ok(()) => released.push(session),
            Err(error) => {
                failed.push(json!({"session_id": session, "error": format!("{error:#}")}));
            }
        }
    }
    let left = match store.delivery_hold().await {
        Ok(left) => left.map_or(0, |left| left.sessions.len()),
        Err(error) => return refused(&format!("{error:#}")),
    };
    let mut next = Vec::new();
    if !released.is_empty() {
        next.extend([RELEASED, OLD_WORKER]);
    }
    if left == 0 {
        next.push(NONE_LEFT);
    }
    let status = if failed.is_empty() {
        StatusCode::OK
    } else {
        StatusCode::CONFLICT
    };
    let answer = json!({
        "released": released, "failed": failed, "still_held": left, "next": next,
    });
    no_store_json(status, answer)
}
