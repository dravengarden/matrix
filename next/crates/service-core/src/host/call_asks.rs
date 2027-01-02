//! The owner answers for calls with a preset that agents never choose, and
//! the calls that were allowed start by themselves.
use super::{Config, calls::Mode};
use crate::{generated::PersonDecision, http::Caller, join::Joined};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use std::{sync::Arc, time::Duration};
use tokio::sync::{Notify, watch};

/// What could not start yet, and what is left after a restart.
const AGAIN: Duration = Duration::from_secs(15);

pub(super) fn routes(cfg: &Config, root: Joined, mut stop: watch::Receiver<bool>) -> Router {
    let Some(policy) = cfg.agent_calls.filter(|p| p.mode != Mode::List) else {
        return Router::new();
    };
    let allowed = Arc::new(Notify::new());
    let (live, starter, wake) = (cfg.everyday.clone(), root.clone(), allowed.clone());
    tokio::spawn(async move {
        loop {
            // An error leaves it for the next look.
            let _ = starter.start_approved(live.calls(policy).limits).await;
            tokio::select! {
                _ = stop.changed() => return,
                () = wake.notified() => {}
                () = tokio::time::sleep(AGAIN) => {}
            }
        }
    });
    Router::new().route(
        "/v1/calls/approval",
        post(
            move |Extension(who): Extension<Caller>, Json(q): Json<PersonDecision>| async move {
                if !root.owns_session(who.clone(), &q.session) {
                    return Err(Code::FORBIDDEN);
                }
                let decided = tokio::task::spawn_blocking(move || root.decide_asks(who, &q))
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?;
                match decided {
                    Ok(true) => {
                        allowed.notify_one();
                        Ok(Code::NO_CONTENT)
                    }
                    // Nothing that the person saw still waits.
                    _ => Err(Code::CONFLICT),
                }
            },
        ),
    )
}
