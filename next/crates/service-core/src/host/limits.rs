//! What the service refuses before the cgroup, the descriptors or the disk do.
use axum::{
    Router,
    extract::Request,
    http::{StatusCode, header},
    middleware::{self, Next},
    response::IntoResponse,
};
use std::{cell::RefCell, collections::VecDeque, path::PathBuf, sync::Arc};
use tokio::sync::{OwnedSemaphorePermit, Semaphore, oneshot};

/// Together below LimitNOFILE of the unit, with room for the ledger and its copies.
const CONNECTIONS: usize = 512;
const SILENT: usize = 1024;
/// The last places are for Machines and the health check, those before them
/// for callers that are signed in.
const MACHINES: usize = 32;
const SIGNED_IN: usize = 64;
/// Free space that new work leaves to running turns and to the neighbours.
const FREE: u64 = 1 << 30;
/// What a copy may still write after it was told that there is room.
const STEP: u64 = 4 << 20;
/// Three local copies and one encrypted copy of it have to fit beside it.
const LEDGER: u64 = 2 << 30;

tokio::task_local! {
    static PLACE: RefCell<Option<Place>>;
}

struct Place {
    _permit: OwnedSemaphorePermit,
    /// One of the last places, for one request at a path of Machines.
    machine: bool,
}

/// A connection takes a place with its first request and keeps it. One that
/// has not sent a request holds none, and gives way to enough newer ones.
/// Machine paths have their last places apart: nobody has proved there yet to
/// be a Machine, so they never get those of the callers that are signed in.
#[derive(Clone)]
pub(super) struct Places {
    people: Arc<Semaphore>,
    machines: Arc<Semaphore>,
}

pub(super) fn for_machines(path: &str) -> bool {
    path == "/healthz" || path.starts_with("/api/machine/")
}

/// The newest connections. Dropping an entry tells that one to give way.
#[derive(Default)]
pub(super) struct Newest(VecDeque<oneshot::Sender<()>>);

impl Newest {
    pub(super) fn serve<C: Future<Output = ()>>(
        &mut self,
        connection: C,
    ) -> impl Future<Output = ()> + use<C> {
        let (entry, older) = oneshot::channel();
        self.0.push_back(entry);
        if self.0.len() > SILENT {
            self.0.pop_front();
        }
        PLACE.scope(RefCell::default(), async {
            let silent = async {
                let _ = older.await;
                if PLACE.with(|p| p.borrow().is_some()) {
                    std::future::pending::<()>().await;
                }
            };
            // A request that has arrived is read before the connection is judged.
            tokio::select! {
                biased;
                () = connection => {},
                () = silent => {},
            }
        })
    }
}

impl Places {
    pub(super) fn new() -> Self {
        Self {
            people: Arc::new(Semaphore::new(CONNECTIONS - MACHINES)),
            machines: Arc::new(Semaphore::new(MACHINES)),
        }
    }

    /// Whether this connection has a place and leaves `spare` others free.
    fn take(&self, spare: usize) -> bool {
        PLACE.with(|place| {
            let mut place = place.borrow_mut();
            if place.as_ref().is_none_or(|p| p.machine) {
                *place = one(&self.people, false);
            }
            if self.people.available_permits() < spare {
                *place = None;
            }
            place.is_some()
        })
    }

    fn take_machine(&self) -> bool {
        PLACE.with(|place| {
            let mut place = place.borrow_mut();
            *place = one(&self.machines, true);
            place.is_some()
        })
    }

    pub(super) fn guard(
        self,
        app: Router,
        signed_in: impl Fn(&Request) -> bool + Clone + Send + Sync + 'static,
    ) -> Router {
        app.layer(middleware::from_fn(move |request: Request, next: Next| {
            let path = request.uri().path();
            let machine = for_machines(path);
            let places = self.clone();
            let admitted = places.take(SIGNED_IN)
                || machine && places.take_machine()
                || signed_in(&request) && places.take(0);
            async move {
                if !admitted {
                    let wait = [(header::RETRY_AFTER, "5"), (header::CONNECTION, "close")];
                    return (StatusCode::SERVICE_UNAVAILABLE, wait).into_response();
                }
                let mut response = next.run(request).await;
                // A spare place is for one request, not for an idle connection.
                let spare = PLACE.with(|p| p.borrow().as_ref().is_some_and(|p| p.machine))
                    || places.people.available_permits() < SIGNED_IN;
                if spare && response.status() != StatusCode::SWITCHING_PROTOCOLS {
                    let close = header::HeaderValue::from_static("close");
                    response.headers_mut().insert(header::CONNECTION, close);
                }
                response
            }
        }))
    }
}

fn one(places: &Arc<Semaphore>, machine: bool) -> Option<Place> {
    let permit = places.clone().try_acquire_owned().ok()?;
    Some(Place {
        _permit: permit,
        machine,
    })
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

    /// Of the ledger and its journal, and what is free beside them.
    pub(super) fn sizes(&self) -> [(&'static str, u64); 3] {
        let size = |path: &std::path::Path| std::fs::metadata(path).map_or(0, |m| m.len());
        [
            ("ledger_bytes", size(&self.ledger)),
            (
                "journal_bytes",
                size(&self.ledger.with_extension("sqlite-wal")),
            ),
            ("disk_free_bytes", self.free_bytes().unwrap_or(0)),
        ]
    }

    /// Sampled target for the copy, encryption and running turns.
    /// upload.py tries to make this much room. No space is reserved.
    pub(super) fn for_a_copy(&self) -> Option<u64> {
        let size = std::fs::metadata(&self.ledger).ok()?.len();
        // No compression credit. A previous upload may still be staging
        // age ciphertext. Publication drops the raw snapshot before
        // expanding the packed copy, so only one raw allocation overlaps.
        let packed = ledger::packed_bound(size)?;
        packed
            .checked_mul(2)?
            .checked_add(size)?
            .checked_add(packed / 100)?
            .checked_add(4 * STEP)?
            .checked_add(self.free)
    }

    pub(super) fn has(&self, bytes: u64) -> bool {
        self.free_bytes().is_some_and(|n| n >= bytes)
    }

    /// Sampled after unfinished copy steps. Other writers can race the check.
    pub(super) fn copy_goes_on(&self) -> bool {
        self.has(self.free.saturating_add(STEP))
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
}

#[cfg(test)]
mod tests {
    use super::*;
    use clock::timeout;
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt, DuplexStream},
        time::Duration,
    };

    fn room(free: u64, most: u64) -> (tempfile::TempDir, Room) {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("ledger.sqlite"), [0; 100]).unwrap();
        let mut room = Room::new(dir.path());
        (room.free, room.most) = (free, most);
        (dir, room)
    }

    #[test]
    fn a_low_disk_and_a_large_ledger_are_full() {
        for (free, most, full) in [(0, 101, false), (0, 100, true), (u64::MAX, 101, true)] {
            let (_dir, room) = room(free, most);
            assert_eq!((room.low(), room.copy_goes_on()), (full, free == 0));
            let copy = room.for_a_copy();
            assert_eq!(
                copy,
                (free == 0).then_some(304 + 8 * STEP + ((8 << 20) + 102) / 100)
            );
        }
        let (dir, room) = room(0, 1000);
        drop(dir);
        assert!(room.low() && !room.copy_goes_on() && room.for_a_copy().is_none());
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

    /// The real HTTP driver, as `serve` accepts connections.
    struct Host {
        app: Router,
        newest: Newest,
        _open: tokio::sync::watch::Sender<bool>,
        closing: tokio::sync::watch::Receiver<bool>,
    }

    impl Host {
        fn new() -> Self {
            let app = Router::new().fallback(|request: Request| async move {
                if request.uri().path().ends_with("/slow") {
                    std::future::pending::<()>().await;
                }
                "here"
            });
            let app = Places::new().guard(app, |r| r.headers().contains_key("person"));
            let (_open, closing) = tokio::sync::watch::channel(false);
            Self {
                app,
                newest: Newest::default(),
                _open,
                closing,
            }
        }

        fn open(&mut self) -> DuplexStream {
            let (client, server) = tokio::io::duplex(4096);
            let serving = super::super::connection(server, self.app.clone(), self.closing.clone());
            tasks::spawn(self.newest.serve(serving));
            client
        }

        async fn ask(&mut self, path: &str, more: &str) -> (DuplexStream, String) {
            let mut client = self.open();
            let head = format!("GET {path} HTTP/1.1\r\nHost: a\r\n{more}\r\n");
            client.write_all(head.as_bytes()).await.unwrap();
            let mut data = [0; 1024];
            let read = timeout(Duration::from_secs(1), client.read(&mut data)).await;
            let text = read.map_or("waits".into(), |n| {
                String::from_utf8_lossy(&data[..n.unwrap()]).into_owned()
            });
            (client, text)
        }
    }

    fn good(answer: &str) -> bool {
        answer.starts_with("HTTP/1.1 200")
    }

    #[tokio::test(start_paused = true)]
    async fn silent_sockets_take_no_place_and_give_way() {
        let mut host = Host::new();
        let mut silent = Vec::new();
        for n in 0..3000 {
            silent.push(host.open());
            if n % 500 == 0 {
                for (path, more) in [("/healthz", ""), ("/api/machine/a", ""), ("/", "")] {
                    assert!(good(&host.ask(path, more).await.1), "{path} after {n}");
                }
            }
        }
        // Well before the header deadline only the newest ones are still open.
        let mut open = 0;
        for client in &mut silent {
            let read = timeout(Duration::from_millis(1), client.read(&mut [0; 1])).await;
            open += usize::from(read.is_err());
        }
        assert!((SILENT - 20..=SILENT).contains(&open), "{open}");
    }

    #[tokio::test(start_paused = true)]
    async fn a_machine_path_never_takes_the_places_of_the_person() {
        let mut host = Host::new();
        let mut held = Vec::new();
        for _ in 0..2 * CONNECTIONS {
            let (client, answer) = host.ask("/api/machine/slow", "").await;
            if answer == "waits" {
                held.push(client);
            }
        }
        assert_eq!(held.len(), CONNECTIONS - SIGNED_IN);
        for _ in 0..SIGNED_IN {
            let (client, answer) = host.ask("/slow", "person: yes\r\n").await;
            assert_eq!(answer, "waits");
            held.push(client);
        }
        // The person in turn takes none of the last places for Machines.
        held.truncate(CONNECTIONS - SIGNED_IN - MACHINES);
        clock::sleep(Duration::from_secs(1)).await;
        for _ in 0..2 * SIGNED_IN {
            let answer = host.ask("/slow", "person: yes\r\n").await;
            held.push(answer.0);
        }
        assert!(good(&host.ask("/healthz", "").await.1));
        assert!(good(&host.ask("/api/machine/a", "").await.1));
    }

    #[tokio::test(start_paused = true)]
    async fn strangers_leave_places_to_the_person_and_both_to_machines() {
        let mut host = Host::new();
        let mut held = Vec::new();
        for _ in 0..CONNECTIONS - MACHINES - SIGNED_IN {
            let (client, answer) = host.ask("/slow", "").await;
            assert_eq!(answer, "waits");
            held.push(client);
        }
        let person = "person: yes\r\n";
        let (_, answer) = host.ask("/", "").await;
        assert!(answer.starts_with("HTTP/1.1 503"), "{answer}");
        assert!(answer.contains("retry-after: 5"), "{answer}");
        // More than there are spare places: none stays with an idle connection.
        for _ in 0..200 {
            for (path, more) in [("/", person), ("/healthz", ""), ("/api/machine/a", "")] {
                let (client, answer) = host.ask(path, more).await;
                assert!(
                    good(&answer) && answer.contains("connection: close"),
                    "{answer}"
                );
                held.push(client);
            }
        }
        for _ in 0..SIGNED_IN {
            held.push(host.ask("/slow", person).await.0);
        }
        assert!(host.ask("/", person).await.1.starts_with("HTTP/1.1 503"));
        assert!(good(&host.ask("/healthz", "").await.1));
        // Ended connections, answered or not, give their places back.
        drop(held);
        clock::sleep(Duration::from_secs(1)).await;
        let (_, answer) = host.ask("/", "").await;
        assert!(
            good(&answer) && !answer.contains("connection: close"),
            "{answer}"
        );
    }
}
