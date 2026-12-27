//! Process boundary. The join owns all session decisions.
mod config;
use crate::http::Caller;
use axum::http::request::Parts;
pub use config::Config;

/// Only the sign-in adapter may mint an identity.
pub trait SignIn: Send + Sync + 'static {
    fn caller(&self, request: &Parts) -> impl Future<Output = Option<Caller>> + Send;
}
pub struct Deny;
impl SignIn for Deny {
    async fn caller(&self, _: &Parts) -> Option<Caller> {
        None
    }
}
mod machine;
mod proof;
mod storage;
mod trust;

use crate::{http, join::Joined};
use anyhow::{Result, ensure};
use axum::{
    Json, Router,
    extract::Request,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
    routing::get,
};
use ledger::Journal;
use std::{
    sync::Arc,
    time::{SystemTime, UNIX_EPOCH},
};
use tokio::sync::watch;

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_millis() as u64
}

pub async fn initialize(cfg: &Config) -> Result<()> {
    cfg.catalog().await?;
    let _journal = Journal::create(&cfg.ledger, &cfg.witness)?;
    trust::Keys::initialize(cfg)
}

pub async fn application(
    cfg: &Config,
    db: Journal,
    sign_in: impl SignIn,
    stop: watch::Receiver<bool>,
) -> Result<Router> {
    let catalog = Arc::new(cfg.catalog().await?);
    if !db.needs_review() {
        Joined::install_events(&db)?;
        storage::Receive::install(&db)?;
    }
    let peers = machine::Machines::new(cfg, db.clone(), stop, |id| {
        storage::Receive::new(id, db.clone())
    })?;
    let service = Joined::new(db.clone(), catalog, cfg.scope.clone())
        .with_admission(|_| crate::join::StartGate::Held);
    let sign_in = Arc::new(sign_in);
    let commands =
        http::router(service).layer(middleware::from_fn(move |req: Request, next: Next| {
            let auth = sign_in.clone();
            async move {
                let (mut parts, body) = req.into_parts();
                parts.extensions.remove::<Caller>();
                let Some(caller) = auth.caller(&parts).await else {
                    return StatusCode::UNAUTHORIZED.into_response();
                };
                parts.extensions.insert(caller);
                next.run(Request::from_parts(parts, body)).await
            }
        }));
    let name = cfg.public_name.clone();
    let routes = peers.clone().routes();
    let health = move || async move {
        let blocked = db.needs_review();
        let backup = db.last_backup_ms();
        let status = if blocked || backup.is_err() {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::OK
        };
        let body = serde_json::json!({
            "blocked": blocked,
            "machine_away_since_ms": peers.away(),
            "last_backup_ms": backup.ok().flatten()
        });
        (status, Json(body))
    };
    let mut router = commands.merge(routes).route("/healthz", get(health));
    for (route, file, mime) in [
        ("/", "index.html", "text/html; charset=utf-8"),
        ("/app.js", "app.js", "text/javascript"),
        ("/app.css", "app.css", "text/css"),
    ] {
        let bytes = axum::body::Bytes::from(std::fs::read(cfg.page.join(file))?);
        router = router.route(
            route,
            get(move || async move { ([(header::CONTENT_TYPE, mime)], bytes) }),
        );
    }
    Ok(
        router.layer(middleware::from_fn(move |req: Request, next: Next| {
            let valid = req
                .headers()
                .get(header::HOST)
                .is_some_and(|v| v.as_bytes().eq_ignore_ascii_case(name.as_bytes()));
            async move {
                if !valid {
                    return StatusCode::MISDIRECTED_REQUEST.into_response();
                }
                next.run(req).await
            }
        })),
    )
}

pub async fn serve(cfg: Config, sign_in: impl SignIn) -> Result<()> {
    ensure!(cfg.witness.is_file(), "missing witness");
    let db = Journal::open(&cfg.ledger, &cfg.witness)?;
    let (shutdown, stop) = watch::channel(false);
    let app = application(&cfg, db.clone(), sign_in, stop.clone()).await?;
    let mut term = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate())?;
    let listener = tokio::net::TcpListener::bind(cfg.listen).await?;
    let mut request =
        tokio::signal::unix::signal(tokio::signal::unix::SignalKind::user_defined1())?;
    let mut stopping = stop;
    tokio::spawn(async move {
        let Some(directory) = cfg.backup else { return };
        let mut hourly = backup_schedule();
        loop {
            tokio::select! {
                biased;
                _ = stopping.changed() => return,
                _ = request.recv() => {},
                _ = hourly.tick() => {},
            }
            if !db.needs_review() {
                let journal = db.clone();
                let path = directory.clone();
                if !matches!(
                    tokio::task::spawn_blocking(move || journal.backup(&path)).await,
                    Ok(Ok(_))
                ) {
                    eprintln!("local ledger backup failed");
                }
            }
        }
    });
    println!("{}", listener.local_addr()?);
    let drain = shutdown.clone();
    axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            term.recv().await;
            shutdown.send_replace(true);
        })
        .await?;
    drain.closed().await;
    Ok(())
}

fn backup_schedule() -> tokio::time::Interval {
    let mut hourly = tokio::time::interval(std::time::Duration::from_secs(3600));
    hourly.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    hourly
}

#[tokio::test(start_paused = true)]
async fn hourly_backup_skips_missed_copies() {
    use std::time::Duration;
    use tokio::time::{Instant, advance};
    let start = Instant::now();
    let hour = Duration::from_secs(60 * 60);
    let mut schedule = backup_schedule();
    assert_eq!(schedule.tick().await, start);
    assert_eq!(schedule.tick().await, start + hour);
    // A slow copy spans two more deadlines. Only one copy is due now.
    advance(hour * 2 + Duration::from_secs(1)).await;
    schedule.tick().await;
    assert_eq!(schedule.tick().await, start + hour * 4);
}
