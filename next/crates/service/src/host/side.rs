use super::{Config, machine::Machines};
use crate::{
    generated::{SideAsk, SideRead},
    http::Caller,
    join::{
        Joined,
        shelved::{Refused, conflict},
    },
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use machine_wire::WorkerSnapshot;
use std::sync::Arc;

fn supports(w: &WorkerSnapshot) -> bool {
    w.agent_session_id.is_some() && w.btw.as_ref().is_some_and(|b| b.supported)
}
pub(super) fn routes(cfg: &Config, root: Joined, machines: Arc<Machines>) -> Router {
    if !cfg.side_questions {
        return Router::new();
    }
    let reader = root.clone();
    let peers = machines.clone();
    Router::new()
        .route(
            "/v1/side/read",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<SideRead>| async move {
                    tokio::task::spawn_blocking(move || {
                        let machine = reader
                            .worker_machine(who, &q.session)
                            .map_err(|_| Code::FORBIDDEN)?;
                        let lane = reader.side_lane(&q.session).map_err(|_| Code::CONFLICT)?;
                        let worker = peers
                            .active_link(&machine)
                            .and_then(|l| l.activity_worker(&q.session).ok())
                            .filter(supports)
                            .map(|w| w.worker_epoch);
                        lane.side_read(&q, worker)
                            .map(Json)
                            .map_err(|_| Code::CONFLICT)
                    })
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
        .route(
            "/v1/side",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<SideAsk>| async move {
                    tokio::spawn(async move {
                        let machine = root
                            .worker_machine(who, &q.session)
                            .map_err(|_| Code::FORBIDDEN)?;
                        let lane = root.side_lane(&q.session).map_err(|_| Code::CONFLICT)?;
                        let link = machines.active_link(&machine).ok_or(Code::CONFLICT)?;
                        let w = link
                            .activity_worker(&q.session)
                            .map_err(|_| Code::CONFLICT)?;
                        if !supports(&w) || w.worker_epoch != q.worker {
                            return Err(Refused::from(Code::CONFLICT));
                        }
                        lane.ask_side(&q, link).await.map_err(conflict)?;
                        Ok(Code::ACCEPTED)
                    })
                    .await
                    .unwrap_or_else(|_| Err(Code::INTERNAL_SERVER_ERROR.into()))
                },
            ),
        )
}
