//! Resolve the call under its actual parent and use the normal prompt-bound stop.
use super::{
    Config,
    calls::{self, Mode},
};
use crate::{
    generated::PersonStop,
    http::Caller,
    join::{Joined, calls::invoke},
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use serde_json::json;

pub(super) fn routes(cfg: &Config, root: Joined) -> Router {
    let Some(policy) = cfg
        .agent_calls
        .filter(|p| cfg.call_view && cfg.call_stop && p.mode != Mode::List)
    else {
        return Router::new();
    };
    Router::new().route(
        "/v1/calls/stop",
        post(
            move |Extension(who): Extension<Caller>, Json(q): Json<PersonStop>| async move {
                if !root.owns_session(who, &q.session) {
                    return Err(Code::FORBIDDEN);
                }
                let args = json!({"call": q.call});
                calls::check(policy.mode, "calls.cancel", &args, Some(&q.operation))
                    .map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
                invoke(
                    &root,
                    Caller::AgentSession { session: q.session },
                    "calls.cancel",
                    args,
                    Some(q.operation),
                    policy.limits,
                )
                .await
                .map(|_| Code::ACCEPTED)
                .map_err(|_| Code::CONFLICT)
            },
        ),
    )
}
