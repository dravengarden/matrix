//! What the service refuses before the cgroup, the descriptors or the disk do.
use crate::{
    generated::{Problem, Request, Response},
    http::{Backend, Caller},
    join::Joined,
    problem,
};
use axum::{
    Router,
    extract::Request as Http,
    http::{Method, StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
};
use std::{path::PathBuf, sync::Arc, time::Duration};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpStream,
    sync::{OwnedSemaphorePermit, Semaphore},
};

/// Below LimitNOFILE of the unit, with room for the ledger and its copies.
const CONNECTIONS: usize = 512;
/// The last places are for Machines and the health check.
const RESERVED: usize = 64;
/// Free space that new work leaves to running turns and to the neighbours.
pub(super) const FREE: u64 = 1 << 30;
/// Three local copies and one encrypted copy of it have to fit beside it.
const LEDGER: u64 = 2 << 30;
const FULL: &str =
    "not accepted: storage is almost full, keep the text and send it again when there is room";

#[derive(Clone)]
pub(super) struct Places(Arc<Semaphore>);

impl Places {
    pub(super) fn new() -> Self {
        Self(Arc::new(Semaphore::new(CONNECTIONS)))
    }

    pub(super) fn take(&self) -> Option<OwnedSemaphorePermit> {
        self.0.clone().try_acquire_owned().ok()
    }

    pub(super) fn guard(&self, app: Router) -> Router {
        let places = self.0.clone();
        app.layer(middleware::from_fn(move |request: Http, next: Next| {
            let path = request.uri().path();
            let first = path == "/healthz" || path.starts_with("/api/machine/");
            let busy = !first && places.available_permits() < RESERVED;
            async move {
                if busy {
                    let wait = [(header::RETRY_AFTER, "5"), (header::CONNECTION, "close")];
                    return (StatusCode::SERVICE_UNAVAILABLE, wait).into_response();
                }
                next.run(request).await
            }
        }))
    }
}

/// Read what the client sends, or a reset can overtake the answer.
pub(super) async fn turn_away(mut stream: TcpStream) {
    let _ = tokio::time::timeout(Duration::from_secs(1), async {
        stream
            .write_all(b"HTTP/1.1 503 Service Unavailable\r\nRetry-After: 5\r\nConnection: close\r\nContent-Length: 0\r\n\r\n")
            .await?;
        stream.shutdown().await?;
        let mut rest = [0; 1024];
        while stream.read(&mut rest).await? > 0 {}
        std::io::Result::Ok(())
    })
    .await;
}

#[derive(Clone)]
pub(super) struct Room {
    ledger: PathBuf,
    free: u64,
    most: u64,
}

impl Room {
    pub(super) fn new(directory: &std::path::Path) -> Self {
        Self {
            ledger: directory.join("ledger.sqlite"),
            free: FREE,
            most: LEDGER,
        }
    }

    pub(super) fn low(&self) -> bool {
        self.free_bytes().is_none_or(|n| n < self.free)
            || self.used().is_none_or(|n| n >= self.most)
    }

    /// A copy may not take the space that the next prompts need.
    pub(super) fn copies(&self) -> bool {
        let size = std::fs::metadata(&self.ledger).map_or(u64::MAX, |m| m.len());
        self.free_bytes()
            .is_some_and(|n| n >= size.saturating_add(self.free))
    }

    fn free_bytes(&self) -> Option<u64> {
        let disk = rustix::fs::statvfs(&self.ledger).ok()?;
        Some(disk.f_bavail.saturating_mul(disk.f_frsize))
    }

    /// A deletion leaves the file as long as it was. Its empty pages are room.
    fn used(&self) -> Option<u64> {
        let size = std::fs::metadata(&self.ledger).ok()?.len();
        if size < self.most {
            return Some(size);
        }
        let read = || -> rusqlite::Result<u64> {
            let db = rusqlite::Connection::open_with_flags(
                &self.ledger,
                rusqlite::OpenFlags::SQLITE_OPEN_READ_ONLY,
            )?;
            let value = |name| db.pragma_query_value(None, name, |r| r.get::<_, u64>(0));
            Ok(value("page_count")?
                .saturating_sub(value("freelist_count")?)
                .saturating_mul(value("page_size")?))
        };
        Some(read().unwrap_or(size))
    }

    /// Large bodies that a page keeps and sends again. Everything that ends,
    /// answers or takes back work stays possible.
    pub(super) fn guard(&self, app: Router) -> Router {
        let room = self.clone();
        app.layer(middleware::from_fn(move |request: Http, next: Next| {
            let path = request.uri().path();
            let grows = request.method() == Method::PUT && path.starts_with("/v1/uploads/")
                || path == "/v1/drafts/library/mutations";
            let full = grows && room.low();
            async move {
                if full {
                    return StatusCode::INSUFFICIENT_STORAGE.into_response();
                }
                next.run(request).await
            }
        }))
    }
}

/// New texts are refused while they can still be refused for certain.
pub(super) struct Roomy(pub(super) Joined, pub(super) Room);

impl Backend for Roomy {
    async fn execute(&self, caller: Caller, request: Request) -> Result<Response, Problem> {
        if matches!(
            request,
            Request::Prompt(_) | Request::Create(_) | Request::Fork(_) | Request::Steer(_)
        ) && let Some((operation, session)) = request.key()
            // A repeated submission gets its receipt. Without a clear answer
            // the ordinary path decides, which never denies an accepted text.
            && self.1.low()
            && !self.0.taken(session, operation).unwrap_or(true)
        {
            return Err(problem("storage", FULL, ""));
        }
        self.0.execute(caller, request).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use axum::{body::Body, routing::get};
    use tower::ServiceExt;

    fn room(free: u64, most: u64) -> (tempfile::TempDir, Room) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ledger.sqlite"), [0; 100]).unwrap();
        let mut room = Room::new(dir.path());
        (room.free, room.most) = (free, most);
        (dir, room)
    }

    async fn status(app: &Router, method: &str, path: &str) -> StatusCode {
        let request = Http::builder().method(method).uri(path);
        let request = request.body(Body::empty()).unwrap();
        app.clone().oneshot(request).await.unwrap().status()
    }

    #[tokio::test]
    async fn a_low_disk_and_a_large_ledger_refuse_only_what_grows() {
        let app = || Router::new().fallback(|| async { StatusCode::NO_CONTENT });
        for (free, most, full) in [(0, 101, false), (0, 100, true), (u64::MAX, 101, true)] {
            let (_dir, room) = room(free, most);
            assert_eq!((room.low(), room.copies()), (full, free == 0));
            let app = room.guard(app());
            let grows = if full {
                StatusCode::INSUFFICIENT_STORAGE
            } else {
                StatusCode::NO_CONTENT
            };
            assert_eq!(status(&app, "PUT", "/v1/uploads/a").await, grows);
            for (method, path) in [("GET", "/v1/uploads/a"), ("POST", crate::PATH)] {
                assert_eq!(status(&app, method, path).await, StatusCode::NO_CONTENT);
            }
        }
        let (dir, room) = room(0, 1000);
        drop(dir);
        assert!(room.low() && !room.copies());
    }

    #[test]
    fn pages_that_a_deletion_left_empty_are_room() {
        let dir = tempfile::tempdir().unwrap();
        let mut room = Room::new(dir.path());
        (room.free, room.most) = (0, 1 << 20);
        let db = rusqlite::Connection::open(&room.ledger).unwrap();
        db.execute_batch("create table t(x); INSERT INTO t VALUES(randomblob(2000000))")
            .unwrap();
        assert!(room.low());
        db.execute_batch("DELETE FROM t").unwrap();
        assert!(std::fs::metadata(&room.ledger).unwrap().len() > room.most);
        assert!(!room.low());
    }

    #[tokio::test]
    async fn a_flood_leaves_the_last_places_to_machines() {
        let places = Places::new();
        let ok = || async { StatusCode::NO_CONTENT };
        let app = places.guard(
            Router::new()
                .route("/healthz", get(ok))
                .route("/api/machine/connect", get(ok))
                .route("/", get(ok)),
        );
        let mut held: Vec<_> = (RESERVED..CONNECTIONS).map(|_| places.take()).collect();
        assert_eq!(status(&app, "GET", "/").await, StatusCode::NO_CONTENT);
        held.push(places.take());
        assert_eq!(
            status(&app, "GET", "/").await,
            StatusCode::SERVICE_UNAVAILABLE
        );
        for path in ["/healthz", "/api/machine/connect"] {
            assert_eq!(status(&app, "GET", path).await, StatusCode::NO_CONTENT);
        }
        held.extend((1..RESERVED).map(|_| places.take()));
        assert!(held.iter().all(Option::is_some) && places.take().is_none());
        drop(held);
        assert_eq!(status(&app, "GET", "/").await, StatusCode::NO_CONTENT);
    }
}
