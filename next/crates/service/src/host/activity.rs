use super::{Config, machine::Machines};
use crate::{
    generated::{WorkRead, WorkStop},
    http::Caller,
    join::Joined,
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use std::sync::Arc;

pub(super) fn routes(cfg: &Config, root: Joined, machines: Arc<Machines>) -> Router {
    if !cfg.activity && !cfg.worker_subagents {
        return Router::new();
    }
    let reader = root.clone();
    let peers = machines.clone();
    let activity = cfg.activity;
    let routes = if activity {
        Router::new().route(
            "/v1/activity",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<WorkRead>| async move {
                    tokio::task::spawn_blocking(move || {
                        let machine = reader
                            .worker_machine(who, &q.session)
                            .map_err(|_| Code::FORBIDDEN)?;
                        let worker = peers
                            .active_link(&machine)
                            .ok_or(Code::CONFLICT)?
                            .activity_worker(&q.session)
                            .map_err(|_| Code::CONFLICT)?;
                        reader
                            .work_list(&worker)
                            .map(Json)
                            .map_err(|_| Code::CONFLICT)
                    })
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
    } else {
        Router::new()
    };
    routes.route(
        "/v1/activity/stop",
        post(
            move |Extension(who): Extension<Caller>, Json(q): Json<WorkStop>| async move {
                tokio::task::spawn_blocking(move || {
                    let machine = root
                        .worker_machine(who, &q.session)
                        .map_err(|_| Code::FORBIDDEN)?;
                    let link = machines.active_link(&machine).ok_or(Code::CONFLICT)?;
                    let worker = link
                        .activity_worker(&q.session)
                        .map_err(|_| Code::CONFLICT)?;
                    let (task, terminal) = root
                        .claim_stop(&worker, &q, activity)
                        .map_err(|_| Code::CONFLICT)?;
                    link.stop_reported(
                        &q.session,
                        &worker,
                        format!("work:{}", q.operation),
                        task,
                        terminal,
                    )
                    .map(|()| Code::ACCEPTED)
                    .map_err(|_| Code::BAD_GATEWAY)
                })
                .await
                .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
            },
        ),
    )
}
