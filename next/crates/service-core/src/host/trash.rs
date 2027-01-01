//! Permanent deletion from Trash, for the signed-in person only, and the slow
//! part after it: what a Machine still has, and sessions whose time is over.
use super::{Config, machine::Machines};
use crate::{
    generated::{TrashAsk, TrashState},
    http::Caller,
    join::Joined,
};
use axum::{
    Extension, Json, Router,
    body::Bytes,
    http::{StatusCode, header},
    response::{IntoResponse, Response},
    routing::get,
};
use signin::SignIn;
use std::{sync::Arc, time::Duration};
use tokio::{sync::watch, time::Instant};

pub(super) const PATH: &str = "/v1/trash";
pub(super) const LIMIT: usize = 1 << 20;
const TICK: Duration = Duration::from_secs(2);
const SWEEP: Duration = Duration::from_secs(60);
/// A person can still open the page and restore something after a long pause.
const FIRST: Duration = Duration::from_secs(120);

pub(super) fn offered(cfg: &Config) -> bool {
    cfg.trash && (cfg.delete_permanently || cfg.empty_trash)
}

pub(super) fn routes(service: Joined, peers: Arc<Machines>, offered: bool) -> Router {
    if !offered {
        return Router::new();
    }
    let reads = service.clone();
    let status = service.clone();
    let clocks = service.clone();
    Router::new()
        .route(
            "/v1/trash/clocks",
            get(move |Extension(caller): Extension<Caller>| async move {
                let Caller::Person { subject } = caller else {
                    return refused(StatusCode::FORBIDDEN, "person required");
                };
                match tokio::task::spawn_blocking(move || clocks.trash_clocks(&subject)).await {
                    Ok(Ok(rows)) => {
                        ([(header::CACHE_CONTROL, "no-store")], Json(rows)).into_response()
                    }
                    _ => refused(StatusCode::SERVICE_UNAVAILABLE, "Trash times unavailable"),
                }
            }),
        )
        .route(
            "/v1/trash/checkouts",
            get(move |Extension(caller): Extension<Caller>| async move {
                let Caller::Person { subject } = caller else {
                    return refused(StatusCode::FORBIDDEN, "person required");
                };
                match tokio::task::spawn_blocking(move || peers.checkout_status(&status, &subject))
                    .await
                {
                    Ok(Ok(rows)) => {
                        ([(header::CACHE_CONTROL, "no-store")], Json(rows)).into_response()
                    }
                    _ => refused(
                        StatusCode::SERVICE_UNAVAILABLE,
                        "Checkout status unavailable",
                    ),
                }
            }),
        )
        .route(
            PATH,
            get(move |caller: Extension<Caller>| answer(reads, caller, None)).post(
                move |caller: Extension<Caller>, body: Bytes| async move {
                    match serde_json::from_slice(&body) {
                        Ok(ask) => answer(service, caller, Some(ask)).await,
                        Err(_) => refused(StatusCode::UNPROCESSABLE_ENTITY, "invalid Trash change"),
                    }
                },
            ),
        )
}

fn refused(status: StatusCode, reason: &str) -> Response {
    (status, Json(serde_json::json!({"reason":reason}))).into_response()
}

async fn answer(
    service: Joined,
    Extension(caller): Extension<Caller>,
    ask: Option<TrashAsk>,
) -> Response {
    if !matches!(caller, Caller::Person { .. }) {
        return refused(StatusCode::FORBIDDEN, "person required");
    }
    let result: Result<anyhow::Result<TrashState>, _> =
        tokio::task::spawn_blocking(move || match ask {
            Some(ask) => service.trash_change(&caller, &ask),
            None => service.trash_waits(),
        })
        .await;
    match result {
        Ok(Ok(state)) => ([(header::CACHE_CONTROL, "no-store")], Json(state)).into_response(),
        // Only this proves that nothing was written.
        Ok(Err(error)) if error.to_string().starts_with("not accepted: ") => refused(
            StatusCode::CONFLICT,
            &error.to_string()["not accepted: ".len()..],
        ),
        _ => refused(StatusCode::SERVICE_UNAVAILABLE, "Trash is unavailable"),
    }
}

/// Nothing here is needed for a deletion to be complete in this service. It
/// begins again after a restart with the records that are left.
pub(super) fn run(
    _cfg: &Config,
    service: Joined,
    peers: Arc<Machines>,
    auth: SignIn,
    mut stop: watch::Receiver<bool>,
) {
    let start = Instant::now();
    tokio::spawn(async move {
        let mut next = start + FIRST;
        let first = service.clone();
        if !matches!(
            tokio::task::spawn_blocking(move || first
                .recall_deletions()
                .and_then(|()| first.settle_rest()))
            .await,
            Ok(Ok(()))
        ) {
            eprintln!("Trash cleanup cannot read what is left");
        }
        loop {
            tokio::select! {
                biased;
                _ = stop.wait_for(|v| *v) => return,
                _ = tokio::time::sleep(TICK) => {},
            }
            let sweep = Instant::now() >= next;
            if sweep {
                next = Instant::now() + SWEEP;
            }
            let (service, peers, auth) = (service.clone(), peers.clone(), auth.clone());
            let done = tokio::task::spawn_blocking(move || -> anyhow::Result<()> {
                let fresh = service.fresh_deletions(sweep);
                // No step and no session waits for one that fails.
                let mut done: Vec<anyhow::Result<()>> = Vec::new();
                for session in &fresh {
                    // Its own programs can no longer ask for anything.
                    done.push(
                        auth.credentials()
                            .revoke(session)
                            .map(drop)
                            .map_err(Into::into),
                    );
                }
                if sweep {
                    done.push(service.erase_late(&fresh));
                    done.push(service.settle_rest());
                }
                done.push(peers.reclaim(&service));
                if sweep {
                    // Stands still while the system sleeps, and never jumps.
                    let expired = service.expire_trash(|| {
                        u64::try_from(start.elapsed().as_millis()).unwrap_or(u64::MAX)
                    });
                    done.push(expired.map(drop));
                }
                done.into_iter().collect()
            })
            .await;
            if !matches!(done, Ok(Ok(()))) {
                eprintln!("Trash cleanup failed, trying again later");
                next = next.max(Instant::now() + SWEEP);
            }
        }
    });
}
