use super::{Config, machine::Machines};
use crate::{
    generated::{SideAsk, SideControl, SideRead, SideState},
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
    !w.drain_requested
        && w.agent_session_id.is_some()
        && w.btw.as_ref().is_some_and(|b| b.supported)
}
pub(super) fn routes(cfg: &Config, root: Joined, machines: Arc<Machines>) -> Router {
    if !cfg.side_questions {
        return Router::new();
    }
    let reader = root.clone();
    let peers = machines.clone();
    let stop = root.clone();
    let controls = machines.clone();
    Router::new()
        .route(
            "/v1/side/control",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<SideControl>| async move {
                    tokio::task::spawn_blocking(move || {
                        let machine = stop
                            .worker_machine(who, &q.session)
                            .map_err(|_| Code::FORBIDDEN)?;
                        let lane = stop.side_lane(&q.session).map_err(|_| Code::CONFLICT)?;
                        let effect = lane
                            .side_effect(&q.session, &q.operation, &q.worker, true)
                            .map_err(|_| Code::CONFLICT)?
                            .ok_or(Code::CONFLICT)?;
                        controls
                            .active_link(&machine)
                            .ok_or(Code::CONFLICT)?
                            .stop_side(&q.session, &q.worker, &effect, q.discard)
                            .map_err(|_| Code::CONFLICT)?;
                        Ok::<_, Code>(Code::ACCEPTED)
                    })
                    .await
                    .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
                },
            ),
        )
        .route(
            "/v1/side/read",
            post(
                move |Extension(who): Extension<Caller>,
                      headers: axum::http::HeaderMap,
                      Json(q): Json<SideRead>| async move {
                    tokio::task::spawn_blocking(move || {
                        let machine = reader
                            .worker_machine(who, &q.session)
                            .map_err(|_| Code::FORBIDDEN)?;
                        let lane = reader.side_lane(&q.session).map_err(|_| Code::CONFLICT)?;

                        let link = peers.active_link(&machine);
                        let worker = link
                            .as_ref()
                            .and_then(|l| l.activity_worker(&q.session).ok())
                            .filter(supports);
                        let mut reply = lane
                            .side_read(&q, worker.as_ref().map(|w| w.worker_epoch.clone()))
                            .map_err(|_| Code::CONFLICT)?;
                        if crate::http::reads(&headers, "side")
                            && let (Some(w), Some(link)) = (worker, link)
                        {
                            if let Some(c) = w.btw {
                                reply.streaming = Some(c.streaming);
                                reply.multi_turn = Some(c.multi_turn);
                                reply.cancel = Some(c.cancel)
                            }
                            if let Some(op) = q.operation
                                && let Some(effect) = lane
                                    .side_effect(&q.session, &op, &w.worker_epoch, false)
                                    .map_err(|_| Code::CONFLICT)?
                                && let Some(p) =
                                    link.side_progress(&q.session, &w.worker_epoch, &effect)
                            {
                                match reply.state {
                                    SideState::Pending => {
                                        reply.partial = Some(p.text);
                                        reply.status = p.status;
                                    }
                                    SideState::Refused if p.cancelled => {
                                        reply.cancelled = Some(true)
                                    }
                                    SideState::Answered => reply.synthetic = Some(p.synthetic),
                                    _ => {}
                                }
                            }
                        }
                        Ok::<_, Code>(Json(reply))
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
                        if !supports(&w)
                            || w.worker_epoch != q.worker
                            || (q.history.as_ref().is_some_and(|h| !h.is_empty())
                                && !w.btw.as_ref().is_some_and(|b| b.multi_turn))
                        {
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
