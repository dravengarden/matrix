//! A person can request only a review, under the same policy as the source.
use super::{
    Config,
    calls::{Mode, check},
};
use crate::{
    generated::*,
    http::Caller,
    join::{Joined, calls},
};
use axum::{
    Extension, Json, Router,
    http::{HeaderMap, StatusCode as Code},
    routing::post,
};
use serde_json::json;

pub(super) fn enabled(cfg: &Config) -> bool {
    cfg.reviews && cfg.agent_calls.is_some_and(|p| p.mode == Mode::Reviews)
}

pub(super) fn routes(cfg: &Config, root: Joined) -> Router {
    let Some(policy) = cfg.agent_calls.filter(|_| enabled(cfg)) else {
        return Router::new();
    };
    let reader = root.clone();
    let live = cfg.everyday.clone();
    Router::new()
        .route(
            "/v1/reviews",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<ReviewStart>| {
                    let limits = live.calls(policy).limits;
                    async move {
                        if !root.owns_session(who, &q.session) {
                            return Err(Code::FORBIDDEN);
                        }
                        if q.request.purpose != CallPurpose::Review
                            || root.person_only_account(&q.request.provider)
                        {
                            return Err(Code::FORBIDDEN);
                        }
                        let args = json!(q.request);
                        check(policy.mode, "calls.start", &args, Some(&q.operation))
                            .map_err(|_| Code::UNPROCESSABLE_ENTITY)?;
                        calls::invoke(
                            &root,
                            Caller::AgentSession { session: q.session },
                            "calls.start",
                            args,
                            Some(q.operation),
                            limits,
                        )
                        .await
                        .map(Json)
                        .map_err(|_| Code::CONFLICT)
                    }
                },
            ),
        )
        .route(
            "/v1/reviews/read",
            post(
                move |Extension(who): Extension<Caller>,
                      headers: HeaderMap,
                      Json(q): Json<ReviewRead>| async move {
                    let result = q.result.is_some();
                    let notes = crate::http::reads(&headers, "call_notes");
                    let rounds = crate::http::reads(&headers, "call_rounds");
                    tokio::task::spawn_blocking(move || {
                        if !reader.owns_session(who, &q.session) {
                            return Err(Code::FORBIDDEN);
                        }
                        calls::reviews(&reader, q, rounds)
                            .map(|mut value| {
                                if result && !notes {
                                    // A page from before refuses what it does not know.
                                    for field in ["state", "earlier"] {
                                        value.as_object_mut().map(|v| v.remove(field));
                                    }
                                }
                                Json(value)
                            })
                            .map_err(|_| Code::CONFLICT)
                    })
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
}
