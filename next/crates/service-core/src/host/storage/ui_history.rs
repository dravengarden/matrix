//! A capped diagnostic cache, deliberately separate from the project ledger.
//! The page projects the old UI spool into catalogued events before upload.
//! Neither log text nor request context is part of this contract.
use super::super::{Config, limits::Room, now};
use crate::{
    account_contract::{UiBatch, UiHistory, UiRecord},
    http::Caller,
};
use anyhow::Result;
use axum::{
    Extension, Json, Router,
    extract::State,
    http::{HeaderMap, StatusCode, header},
    routing::get,
};
use rusqlite::{Connection, OpenFlags};
use sha2::{Digest, Sha256};
use std::path::PathBuf;

const PATH: &str = "/v1/settings/ui-history";
const WEEK: u64 = 7 * 86_400_000;
/// The page shows the newest of one week. The digest of an agent compares
/// days, so more are kept, as long as the old Matrix kept them.
const KEPT: u64 = 45 * 86_400_000;
const PAGE: usize = 1024;
const ROWS: usize = 8192;

#[derive(Clone)]
struct Cache {
    path: PathBuf,
    scope: [u8; 32],
    owner: String,
    room: Room,
}

pub(super) fn routes(cfg: &Config) -> Router {
    Cache::new(
        &cfg.ledger,
        &cfg.service_id,
        &cfg.signin.issuer,
        &cfg.signin.owner,
    )
    .router()
}

impl Cache {
    fn new(dir: &std::path::Path, service: &str, issuer: &str, owner: &str) -> Self {
        let mut hash = Sha256::new();
        for field in [service, issuer, owner] {
            hash.update(field.len().to_le_bytes());
            hash.update(field);
        }
        Self {
            path: dir.join("ui-history.sqlite"),
            scope: hash.finalize().into(),
            owner: owner.into(),
            room: Room::new(dir),
        }
    }
    fn router(self) -> Router {
        Router::new()
            .route(PATH, get(read).post(write))
            .with_state(self)
    }
    fn authorize(&self, caller: Caller) -> Result<(), StatusCode> {
        match caller {
            Caller::Person { subject } if subject == self.owner => Ok(()),
            _ => Err(StatusCode::FORBIDDEN),
        }
    }
    fn open(&self) -> Result<Connection> {
        let db = Connection::open_with_flags(
            &self.path,
            OpenFlags::default() | OpenFlags::SQLITE_OPEN_NOFOLLOW,
        )?;
        db.busy_timeout(std::time::Duration::from_secs(1))?;
        db.execute_batch("PRAGMA trusted_schema=OFF;
          CREATE TABLE IF NOT EXISTS ui(scope BLOB NOT NULL,digest TEXT NOT NULL,slot INTEGER NOT NULL,
          at INTEGER NOT NULL,body BLOB NOT NULL,PRIMARY KEY(scope,digest,slot)) STRICT;
          CREATE INDEX IF NOT EXISTS newest ON ui(at DESC);")?;
        Ok(db)
    }
    fn save(&self, batch: UiBatch) -> Result<()> {
        let mut db = self.open()?;
        let tx = db.transaction()?;
        let at = now();
        for mut item in batch.items {
            item.ts_ms = item.ts_ms.clamp(at.saturating_sub(WEEK), at + 300_000);
            let row = UiRecord {
                digest: batch.digest.clone(),
                surface: batch.surface.clone(),
                build: batch.build.clone(),
                item,
            };
            tx.execute(
                "INSERT INTO ui VALUES(?,?,?,?,?) ON CONFLICT(scope,digest,slot) DO NOTHING",
                (
                    &self.scope[..],
                    &row.digest,
                    row.item.index,
                    row.item.ts_ms,
                    serde_json::to_vec(&row)?,
                ),
            )?;
        }
        // Keep one extra row to distinguish a full window from a truncated one.
        tx.execute(
            "DELETE FROM ui WHERE at<? OR rowid IN
            (SELECT rowid FROM ui ORDER BY at DESC,rowid DESC LIMIT -1 OFFSET ?)",
            (at.saturating_sub(KEPT), ROWS + 1),
        )?;
        tx.commit()?;
        Ok(())
    }
    fn history(&self, all: bool) -> Result<UiHistory> {
        let (time, most) = if all { (KEPT, ROWS) } else { (WEEK, PAGE) };
        let mut history = UiHistory {
            items: vec![],
            truncated: false,
        };
        if !self.path.try_exists()? {
            return Ok(history);
        }
        let db = self.open()?;
        let mut stmt = db.prepare(
            "SELECT body FROM ui WHERE scope=? AND at>=? ORDER BY at DESC,rowid DESC LIMIT ?",
        )?;
        let mut rows = stmt.query((&self.scope[..], now().saturating_sub(time), most + 1))?;
        while let Some(row) = rows.next()? {
            if history.items.len() == most {
                history.truncated = true;
                break;
            }
            history
                .items
                .push(serde_json::from_slice(row.get_ref(0)?.as_blob()?)?);
        }
        Ok(history)
    }
}

async fn read(
    State(cache): State<Cache>,
    Extension(who): Extension<Caller>,
    headers: HeaderMap,
) -> Result<impl axum::response::IntoResponse, StatusCode> {
    cache.authorize(who)?;
    let all = headers.get("matrix-history").is_some_and(|v| v == "all");
    let result = tokio::task::spawn_blocking(move || cache.history(all))
        .await
        .ok()
        .and_then(Result::ok)
        .ok_or(StatusCode::SERVICE_UNAVAILABLE)?;
    Ok(([(header::CACHE_CONTROL, "no-store")], Json(result)))
}

async fn write(
    State(cache): State<Cache>,
    Extension(who): Extension<Caller>,
    body: axum::body::Bytes,
) -> Result<StatusCode, StatusCode> {
    cache.authorize(who)?;
    let batch: UiBatch = serde_json::from_slice(&body).map_err(|_| StatusCode::BAD_REQUEST)?;
    if batch.digest.len() != 64
        || batch
            .items
            .iter()
            .any(|row| row.trace_id.as_ref().is_some_and(|s| s.len() != 32))
    {
        return Err(StatusCode::BAD_REQUEST);
    }
    tokio::task::spawn_blocking(move || {
        if cache.room.low() {
            return Err(StatusCode::SERVICE_UNAVAILABLE);
        }
        cache
            .save(batch)
            .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?;
        Ok(StatusCode::NO_CONTENT)
    })
    .await
    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::account_contract::UiFailure;
    use axum::{
        body::{Body, to_bytes},
        http::Request,
    };
    use serde_json::json;
    use tower::ServiceExt;

    #[tokio::test]
    async fn diagnostics_survive_a_restart_only_for_the_same_owner_and_service() -> Result<()> {
        let root = tempfile::tempdir()?;
        std::fs::write(root.path().join("ledger.sqlite"), [])?;
        let cache = || Cache::new(root.path(), "service", "issuer", "owner");
        let owner = Caller::Person {
            subject: "owner".into(),
        };
        let app = cache().router().layer(Extension(owner.clone()));
        let mut batch = json!({"digest":"a".repeat(64),"surface":"phone","build":"v1",
            "items":[{"index":0,"ts_ms":now(),"code":"network_dot_anomaly_dot_bootstrap_failed","level":"warning"}]});
        let request = |data: &serde_json::Value| {
            Request::post(PATH)
                .body(Body::from(data.to_string()))
                .unwrap()
        };
        assert_eq!(app.clone().oneshot(request(&batch)).await?.status(), 400);
        batch["surface"] = json!("mobile");
        for _ in 0..2 {
            assert_eq!(app.clone().oneshot(request(&batch)).await?.status(), 204);
        }
        batch["items"][0]["msg"] = json!("private");
        assert_eq!(app.clone().oneshot(request(&batch)).await?.status(), 400);
        let read = || Request::get(PATH).body(Body::empty()).unwrap();
        for caller in [
            Caller::Person {
                subject: "other".into(),
            },
            Caller::AgentSession {
                session: "n-a".into(),
            },
        ] {
            let foreign = cache().router().layer(Extension(caller));
            assert_eq!(foreign.clone().oneshot(read()).await?.status(), 403);
            assert_eq!(foreign.oneshot(request(&batch)).await?.status(), 403);
        }
        for (service, issuer, person) in [
            ("new", "issuer", "owner"),
            ("service", "new", "owner"),
            ("service", "issuer", "other"),
        ] {
            assert!(
                Cache::new(root.path(), service, issuer, person)
                    .history(false)?
                    .items
                    .is_empty()
            );
        }
        let reply = cache()
            .router()
            .layer(Extension(owner))
            .oneshot(read())
            .await?;
        assert_eq!(reply.headers()[header::CACHE_CONTROL], "no-store");
        let history: UiHistory =
            serde_json::from_slice(&to_bytes(reply.into_body(), 65536).await?)?;
        assert_eq!(history.items.len(), 1);
        assert_eq!(history.items[0].build, "v1");
        // More than a page, ordered even at a shared clock tick.
        let item = history.items[0].item.clone();
        for n in 0..16 {
            let items = (0..64)
                .map(|index| UiFailure {
                    index,
                    ..item.clone()
                })
                .collect();
            cache().save(UiBatch {
                digest: format!("{n:064x}"),
                surface: history.items[0].surface.clone(),
                build: "v2".into(),
                items,
            })?;
        }
        let newest = cache().history(false)?;
        assert_eq!(newest.items.len(), 1024);
        assert!(newest.truncated);
        assert_eq!(newest.items[0].item.index, 63);
        assert!(newest.items.iter().all(|r| r.build == "v2"));
        // The page has its week, and the digest what was kept before it.
        let all = cache().history(true)?;
        assert_eq!((all.items.len(), all.truncated), (1025, false));
        Ok(())
    }
}
