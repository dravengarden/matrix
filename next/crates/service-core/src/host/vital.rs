//! The health answer. Anybody may ask for it without signing in, so it never
//! waits for the ledger: it tells from memory what was seen last. Who comes
//! over the edge hears whether all is well. The rest is for programs of this
//! host, which ask the loopback address themselves.
use crate::join::Joined;
use axum::{
    Json, Router,
    http::{HeaderMap, StatusCode},
    routing::get,
};
use clock::Instant;
use ledger::Journal;
use std::{collections::BTreeMap, time::Duration};
use tokio::sync::watch;

const EVERY: Duration = Duration::from_secs(1);
/// A ledger that nobody could ask for so long is no healthy one.
const OLD: Duration = Duration::from_secs(30);

#[derive(Clone, Copy)]
struct Seen {
    at: Instant,
    blocked: bool,
    backup: Result<Option<u64>, ()>,
}

fn look(db: &Journal) -> Seen {
    Seen {
        at: Instant::now(),
        blocked: db.needs_review(),
        backup: db.last_backup_ms().map_err(drop),
    }
}

#[derive(Clone)]
pub(super) struct Vital(watch::Receiver<Seen>, Journal);

impl Vital {
    /// The first look is before anybody can ask.
    pub(super) fn watch(db: Journal, mut stop: watch::Receiver<bool>) -> Self {
        let (tell, seen) = watch::channel(look(&db));
        let own = db.clone();
        tasks::spawn(async move {
            loop {
                tokio::select! {
                    _ = stop.changed() => return,
                    _ = clock::sleep(EVERY) => {},
                }
                let db = db.clone();
                let Ok(now) = tasks::blocking(move || look(&db)).await else {
                    continue;
                };
                if tell.send(now).is_err() {
                    return;
                }
            }
        });
        Self(seen, own)
    }

    /// Whether it is blocked, and the last copy.
    pub(super) fn now(&self) -> (bool, Result<Option<u64>, ()>) {
        let seen = *self.0.borrow();
        let old = seen.at.elapsed() > OLD;
        (seen.blocked, if old { Err(()) } else { seen.backup })
    }
}

pub(super) fn route(
    vital: Vital,
    service: Joined,
    away: impl Fn() -> BTreeMap<String, Option<u64>> + Clone + Send + Sync + 'static,
    low: impl Fn() -> bool + Clone + Send + Sync + 'static,
) -> Router {
    let health = move |headers: HeaderMap| async move {
        let (blocked, backup) = vital.now();
        let status = if blocked || backup.is_err() {
            StatusCode::SERVICE_UNAVAILABLE
        } else {
            StatusCode::OK
        };
        // The edge adds this to every request and nobody can take it off.
        if headers.contains_key("x-forwarded-for") {
            return (status, Json(serde_json::json!({"blocked": blocked})));
        }
        let mut body = serde_json::json!({
            "blocked": blocked,
            "machine_away_since_ms": away(),
            "last_backup_ms": backup.ok().flatten(),
            // From memory and the length of a file.
            "ledger": super::strain::report(&vital.1)
        });
        if low() {
            body["storage_low"] = true.into();
        }
        // The others go on, so this service still answers as healthy.
        if let Some(faults) = service.dispatch_faults() {
            body["dispatch_faults"] = faults;
        }
        if !blocked {
            body["records_checked"] = service.records_checked().into();
        }
        (status, Json(body))
    };
    Router::new().route("/healthz", get(health))
}

#[cfg(test)]
mod tests {
    use super::*;
    use anyhow::Result;
    use std::sync::mpsc;
    use tower::ServiceExt as _;

    fn ledger(root: &std::path::Path) -> Result<Journal> {
        Journal::create(&root.join("db"), &root.join("stamp"))
    }

    /// Holds the ledger until it is told to stop, or for some seconds.
    fn hold(db: &Journal) -> Result<mpsc::Sender<()>> {
        let (release, held) = mpsc::channel();
        let (holds, sure) = mpsc::channel();
        let db = db.clone();
        tasks::thread(move || {
            db.write_with(|_| {
                holds.send(())?;
                let _ = clock::recv_timeout(&held, Duration::from_secs(3));
                Ok(())
            })
        });
        sure.recv()?;
        Ok(release)
    }

    #[tasks::test]
    async fn the_health_answer_does_not_wait_for_the_ledger() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = ledger(root.path())?;
        Joined::install_events(&db)?;
        db.write_with(|tx| {
            tx.execute_batch(
                "CREATE TABLE IF NOT EXISTS link_views(session TEXT PRIMARY KEY,body BLOB);
                 INSERT INTO link_views VALUES('n-b',CAST('no record' AS BLOB));",
            )?;
            Ok(())
        })?;
        let service = Joined::new(db.clone(), std::sync::Arc::default(), "one".into());
        // The Machine told something of a session whose record is broken.
        service.refused_by_line("n-b");
        let (_go, stop) = watch::channel(false);
        let vital = Vital::watch(db.clone(), stop);
        let app = route(vital, service, BTreeMap::new, || false);
        let _release = hold(&db)?;
        let began = clock::Instant::now();
        let ask = axum::http::Request::get("/healthz").body(axum::body::Body::empty())?;
        let answer = app.clone().oneshot(ask).await?;
        assert_eq!(answer.status(), StatusCode::OK);
        let body = axum::body::to_bytes(answer.into_body(), 4096).await?;
        let took = began.elapsed();
        assert!(took < Duration::from_secs(1), "it waited {took:?}");
        let health: serde_json::Value = serde_json::from_slice(&body)?;
        assert_eq!(health["dispatch_faults"]["sessions"], 1, "{health}");
        assert_eq!(health["blocked"], false);
        assert!(health["ledger"]["over_limit"].is_u64(), "{health}");
        assert_eq!(health["records_checked"], false);
        let ask = axum::http::Request::get("/healthz").header("x-forwarded-for", "100.64.0.7");
        let answer = app.oneshot(ask.body(axum::body::Body::empty())?).await?;
        assert_eq!(answer.status(), StatusCode::OK);
        let body = axum::body::to_bytes(answer.into_body(), 4096).await?;
        assert_eq!(&body[..], br#"{"blocked":false}"#);
        Ok(())
    }

    #[tokio::test(start_paused = true)]
    async fn a_ledger_that_nobody_reached_for_long_is_not_healthy() -> Result<()> {
        let root = tempfile::tempdir()?;
        let db = ledger(root.path())?;
        let (_go, stop) = watch::channel(false);
        let vital = Vital::watch(db.clone(), stop);
        assert_eq!(vital.now(), (false, Ok(None)));
        let _release = hold(&db)?;
        tokio::time::advance(OLD + EVERY).await;
        assert_eq!(vital.now(), (false, Err(())));
        Ok(())
    }
}
