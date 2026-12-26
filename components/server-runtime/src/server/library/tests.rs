use std::{
    collections::HashMap,
    path::{Path, PathBuf},
    process::{Command as Process, Stdio},
    time::Instant,
};

use rand::{Rng as _, SeedableRng as _, rngs::StdRng, seq::SliceRandom as _};
use serde_json::{Value, json};
use tokio::{sync::watch, task::JoinHandle};

use super::{sessions::Sessions, *};
use crate::{
    core::{PersistenceHealth, SessionOrigin, StoreSink},
    digest::hex_sha256,
    ledger_format::{self, LedgerState},
    server::{
        actor_commands::Source,
        background_jobs,
        home_admission_http::startup::OpenedHomeAdmission,
        principal::tests::{open, rows, state, store},
        restore_hub_from_store,
    },
    session_folders::FolderActor,
    store::preferences::faults::{KILL_AT, failing_at},
};

mod actor_routes;
mod actors;
mod agents;
mod draft_routes;
mod drafts;
mod erase;
mod fence;
mod folder_only;
mod folders;
mod futures;
mod import;
mod marks;
mod moves;
mod purge;
mod removals;
mod side;
mod startup;
mod switch;
mod transfers;
mod trash;

/// Settle the sessions of a Hub that has all of them.
async fn settle_drafts(
    hub: &Hub,
    store: &Store,
    home: &Arc<HomeAdmissionHttpService>,
) -> Result<()> {
    let actors = &Source::default();
    let sessions = Sessions { hub, store, actors };
    sessions.settle(home).await
}

/// The directory a child process works in.
const DIR: &str = "MATRIX_TEST_LIBRARY_DIR";
/// A `SQLite` file with only the order rows of a real Store.
const COPY: &str = "MATRIX_TEST_LIBRARY_COPY";

/// What the host records once no older release can be activated.
pub(in crate::server) fn floor(dir: &Path) -> PathBuf {
    floor_of(dir, ledger_format::LIBRARY_ORDERS)
}

fn floor_of(dir: &Path, format: u32) -> PathBuf {
    let path = dir.join("library-floor.json");
    let floor = json!({"schema": 1, "machine": "test", "readerSchema": format});
    std::fs::write(&path, floor.to_string()).unwrap();
    path
}

/// The move of a later release, which writes the format.
pub(in crate::server) async fn move_to(
    store: &Store,
    home: &OpenedHomeAdmission,
    dir: &Path,
) -> Result<()> {
    let ledger = home.service.ledger().await.unwrap();
    let commands = commands(&home.service);
    store
        .move_library_for_test(&ledger, &floor(dir), commands)
        .await
}

/// The folders and drafts go as well.
pub(in crate::server) async fn move_all_to(
    store: &Store,
    home: &OpenedHomeAdmission,
    dir: &Path,
) -> Result<()> {
    move_to(store, home, dir).await?;
    let ledger = home.service.ledger().await.unwrap();
    let floor = floor_of(dir, ledger_format::LIBRARY);
    let commands = commands(&home.service);
    store
        .move_library_contents_for_test(&state(dir), &ledger, &floor, commands)
        .await
}

/// Owners with short names. An account of the server needs a longer ID.
async fn users(store: &Store) {
    let users = "INSERT INTO users(id,username,password_algo,password_hash)
        VALUES ('alice','alice','none','none'),('bob','bob','none','none')";
    store.execute_for_test(users).await.unwrap();
}

/// A Home can be opened again once the last user of this one has ended.
pub(in crate::server) async fn gone<T>(runtime: &Weak<T>) {
    let ended = async {
        while runtime.strong_count() > 0 {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
    };
    let ended = tokio::time::timeout(Duration::from_secs(20), ended).await;
    ended.expect("something still uses the Home");
}

/// A server with only its Store, write queue, Hub and Home.
struct Server {
    store: Store,
    hub: Hub,
    home: OpenedHomeAdmission,
    stop: watch::Sender<bool>,
    writer: JoinHandle<()>,
}

impl Server {
    /// In the order of a real start.
    async fn start(dir: &Path) -> Self {
        let store = store(dir).await;
        // The Machine of the sessions that `create` makes.
        store
            .execute_for_test(
                "INSERT OR IGNORE INTO machines(id,display_name,connection_mode,platform,architecture)
                 VALUES ('local','Local','outbound_wss','linux','x86_64')",
            )
            .await
            .unwrap();
        store.locate_library(Some(state(dir)), None).await.unwrap();
        let health = Arc::new(PersistenceHealth::default());
        let (sink, writes) = StoreSink::channel(1_024, health.clone());
        let hub = Hub::with_store(Some(sink));
        let (stop, stopped) = watch::channel(false);
        // Before the write queue, which would get in the way of its writes.
        restore_hub_from_store(&store, &hub).await.unwrap();
        let writer = tokio::spawn(background_jobs::run_store_writer_with_acks(
            store.clone(),
            writes,
            health,
            stopped,
            Some(hub.store_ack_sink()),
        ));
        let home = open(dir).await;
        super::start(Some(&store), &home.service, &hub).await;
        Self {
            store,
            hub,
            home,
            stop,
            writer,
        }
    }

    fn create(&self, id: &str) {
        self.hub.create_local_session(
            id.into(),
            "codex".into(),
            "/tmp".into(),
            id.into(),
            SessionOrigin::Web,
            false,
        );
    }

    async fn flushed(&self) {
        assert!(self.hub.store_barrier().unwrap().await.unwrap().unwrap());
    }

    /// The order of the last stop of a server.
    async fn stop(self) {
        settle(Some(&self.store), &self.hub).await;
        self.close().await;
    }

    async fn close(self) {
        let runtime = Arc::downgrade(&self.home.runtime().unwrap());
        self.home.shutdown().await.unwrap();
        self.stop.send_replace(true);
        self.writer.await.unwrap();
        drop((self.home, self.store, self.hub));
        gone(&runtime).await;
    }

    /// Everything the sidebar gets of the orders.
    fn sidebar(&self) -> Value {
        let sessions: Vec<_> = self.hub.session_list().into_iter().map(|s| s.id).collect();
        json!([
            sessions,
            self.hub.sync_value("order"),
            self.hub.sync_value("workspace-order")
        ])
    }

    fn reorder(&self, owner: &str, id: String, keys: &[String]) {
        let actor = FolderActor {
            user_id: Some(owner.into()),
            sees_all: false,
        };
        self.hub
            .sync_apply_as(
                &actor,
                "workspace-order",
                id,
                "reorder",
                &json!({"order": keys}),
            )
            .unwrap();
    }
}

fn old_rows(dir: &Path) -> [Vec<Vec<String>>; 2] {
    let path = dir.join("main.sqlite");
    [
        rows(
            &path,
            "SELECT owner_user_id,value FROM workspace_item_order
             WHERE owner_user_id<>'matrix.library' ORDER BY 1",
        ),
        rows(
            &path,
            "SELECT id,coalesce(CAST(position AS TEXT),'none') FROM sessions ORDER BY 1",
        ),
    ]
}

fn mark(dir: &Path) -> Option<String> {
    let query = "SELECT value FROM workspace_item_order WHERE owner_user_id='matrix.library'";
    rows(&dir.join("main.sqlite"), query)
        .pop()
        .and_then(|mut row| row.pop())
}

fn ledger_has_moved(dir: &Path) -> bool {
    let query = "SELECT digest FROM core_library_orders_moved";
    !rows(&state(dir).join("home.sqlite3"), query).is_empty()
}

/// One step of a user, the same in both servers.
async fn step(servers: [&Server; 2], random: &mut StdRng, known: &mut Vec<String>, n: usize) {
    match random.gen_range(0..10) {
        0 | 1 => {
            let id = format!("s{n}");
            servers.iter().for_each(|server| server.create(&id));
            known.push(id);
        }
        2 if known.len() > 4 => {
            let gone = known.swap_remove(random.gen_range(0..known.len()));
            for server in servers {
                server.hub.delete_session(&gone);
            }
        }
        3..=5 => {
            let mut order = known.clone();
            order.shuffle(random);
            order.truncate(random.gen_range(0..=known.len()));
            for server in servers {
                let args = json!({"order": order});
                let id = format!("order-{n}");
                server
                    .hub
                    .sync_apply("order", id, "reorder", &args)
                    .unwrap();
            }
        }
        _ => {
            let mut keys: Vec<_> = known.iter().map(|id| format!("session:{id}")).collect();
            keys.push(format!("draft:d{}", n % 7));
            keys.push("session:gone-long-ago".into());
            keys.shuffle(random);
            keys.truncate(random.gen_range(1..=keys.len()));
            let owner = ["alice", "bob"][n % 2];
            for server in servers {
                server.reorder(owner, format!("workspace-{n}"), &keys);
            }
        }
    }
}

/// Today's code runs in one server, and the ledger is behind the other. Both
/// are stopped in the usual way or killed after a flush, again and again.
#[tokio::test(flavor = "multi_thread")]
async fn both_places_give_the_same_sidebar_over_random_changes_and_restarts() {
    for seed in 0..4 {
        let (old_dir, new_dir) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        let mut random = StdRng::seed_from_u64(seed);
        let mut known = Vec::new();
        let mut frozen = None;
        for round in 0..6 {
            let old = Server::start(old_dir.path()).await;
            let new = Server::start(new_dir.path()).await;
            assert_eq!(old.sidebar(), new.sidebar(), "seed {seed} round {round}");
            for n in 0..25 {
                if round == 2 && n == 10 {
                    // The write queue is not empty: it waits for the move.
                    move_to(&new.store, &new.home, new_dir.path())
                        .await
                        .unwrap();
                    new.flushed().await;
                    let workspace = old_rows(new_dir.path())[0].clone();
                    frozen = Some(workspace);
                }
                step([&old, &new], &mut random, &mut known, round * 100 + n).await;
            }
            assert_eq!(old.sidebar(), new.sidebar(), "seed {seed} round {round}");
            if round % 2 == 0 {
                old.stop().await;
                new.stop().await;
            } else {
                for server in [old, new] {
                    server.flushed().await;
                    server.close().await;
                }
            }
        }
        assert!(ledger_has_moved(new_dir.path()));
        assert_eq!(mark(new_dir.path()).unwrap(), r#"["moved"]"#);
        assert_eq!(Some(old_rows(new_dir.path())[0].clone()), frozen);
    }
}

async fn seed(dir: &Path) -> Value {
    let server = Server::start(dir).await;
    for id in ["a", "b", "c", "d"] {
        server.create(id);
    }
    let order = json!({"order": ["c", "a", "b"]});
    server
        .hub
        .sync_apply("order", "first".into(), "reorder", &order)
        .unwrap();
    server.create("without-a-position");
    let keys = ["session:gone", "session:c", "draft:x", "session:a"].map(String::from);
    server.reorder("alice", "first".into(), &keys);
    let sidebar = server.sidebar();
    server.stop().await;
    sidebar
}

#[tokio::test(flavor = "multi_thread")]
async fn nothing_moves_before_older_releases_are_refused() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let before = seed(dir).await;
    let server = Server::start(dir).await;
    let ledger = server.home.service.ledger().await.unwrap();
    let older = ledger_format::LIBRARY_ORDERS - 1;
    let older = json!({"schema": 1, "readerSchema": older}).to_string();
    for text in ["", older.as_str()] {
        let path = dir.join("other-floor.json");
        std::fs::write(&path, text).unwrap();
        let commands = commands(&server.home.service);
        let refused = server.store.move_library_for_test(&ledger, &path, commands);
        assert_eq!(
            refused.await.unwrap_err().to_string(),
            "rollback_release_unverified"
        );
        assert_eq!(mark(dir), None);
    }
    drop(ledger);
    server.stop().await;

    // Also with the floor, no start moves the orders before a person has had the
    // contents moved.
    assert!(ledger_format::WRITES.contains(&ledger_format::LIBRARY_ORDERS));
    let store = store(dir).await;
    let floor = floor(dir);
    store
        .locate_library(Some(state(dir)), Some(floor))
        .await
        .unwrap();
    let home = open(dir).await;
    super::start(Some(&store), &home.service, &Hub::new()).await;
    assert!(!store.library_is_home().await);
    assert_eq!(mark(dir), None);
    assert_eq!(ledger_format::inspect(&state(dir)), LedgerState::Unused);
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop((store, home));
    gone(&runtime).await;
    let server = Server::start(dir).await;
    assert_eq!(server.sidebar(), before);
    server.stop().await;
}

/// A library that is not there, for as long as `down` says.
struct Unreliable {
    down: watch::Receiver<Option<&'static str>>,
    library: Arc<dyn LibraryCommands>,
}

impl LibraryCommands for Unreliable {
    fn command(&self, command: Command) -> Pin<Box<dyn Future<Output = Result<Reply>> + Send>> {
        let mut down = self.down.clone();
        let answer = self.library.command(command);
        Box::pin(async move {
            if *down.borrow() == Some("failing") {
                bail!("the ledger is full");
            }
            down.wait_for(Option::is_none).await?;
            answer.await
        })
    }

    fn closed(&self) -> bool {
        false
    }
}

/// Every session shares the write queue, so a library that hangs or fails must
/// not stop it. The newest order is stored once the library is back.
#[tokio::test(flavor = "multi_thread")]
async fn a_library_that_hangs_or_fails_holds_up_no_other_write() {
    for how in ["hanging", "failing"] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        seed(dir).await;
        let server = Server::start(dir).await;
        let (up, down) = watch::channel(None);
        let library = commands(&server.home.service);
        let unreliable = Arc::new(Unreliable { down, library });
        let ledger = server.home.service.ledger().await.unwrap();
        server
            .store
            .move_library_for_test(&ledger, &floor(dir), unreliable)
            .await
            .unwrap();
        drop(ledger);
        up.send_replace(Some(how));
        let started = Instant::now();
        let keys = |n| ["session:b".to_owned(), format!("draft:d{n}")];
        // Only the first may use up the patience.
        for n in 0..4 {
            server.reorder("alice", format!("late-{n}"), &keys(n));
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        server.create("later");
        server.flushed().await;
        assert!(started.elapsed() < Duration::from_secs(4), "{how}");
        let saved = "SELECT id FROM sessions WHERE id='later'";
        assert_eq!(rows(&dir.join("main.sqlite"), saved).len(), 1, "{how}");
        assert!(!server.store.settle_library().await, "{how}");
        server.reorder("alice", "last".into(), &keys(9));
        up.send_replace(None);
        let stored = async {
            while !server.store.settle_library().await {
                tokio::time::sleep(Duration::from_millis(50)).await;
            }
        };
        let stored = tokio::time::timeout(Duration::from_secs(20), stored).await;
        stored.expect("the order is tried again");
        server.flushed().await;
        let sidebar = server.sidebar();
        assert_eq!(sidebar[2]["alice"][1], "draft:d9", "{how}");
        server.stop().await;
        let server = Server::start(dir).await;
        assert_eq!(server.sidebar(), sidebar, "{how}");
        server.stop().await;
    }
}

/// The Hub starts with what the first look found, so it may not write an order
/// that began empty over one that is only unreadable now.
#[tokio::test(flavor = "multi_thread")]
async fn an_unreadable_order_is_neither_guessed_nor_replaced() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let before = seed(dir).await;
    let server = Server::start(dir).await;
    move_to(&server.store, &server.home, dir).await.unwrap();
    server.stop().await;
    let kept = |dir: &Path| {
        let query = "SELECT list,owner,value FROM core_library_orders ORDER BY 1,2";
        rows(&state(dir).join("home.sqlite3"), query)
    };
    let orders = kept(dir);

    let (ledger, away) = (state(dir), dir.join("away"));
    std::fs::rename(&ledger, &away).unwrap();
    let store = store(dir).await;
    store
        .locate_library(Some(ledger.clone()), None)
        .await
        .unwrap();
    assert!(store.load_workspace_orders().await.unwrap().is_empty());
    std::fs::rename(&away, &ledger).unwrap();
    let home = open(dir).await;
    super::start(Some(&store), &home.service, &Hub::new()).await;
    let new = ["session:d".to_owned()];
    store.update_workspace_order("alice", &new).await.unwrap();
    store.update_session_order(&["d".to_owned()]).await.unwrap();
    assert!(store.load_workspace_orders().await.unwrap().is_empty());
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop((store, home));
    gone(&runtime).await;
    assert_eq!(kept(dir), orders);

    let server = Server::start(dir).await;
    assert_eq!(server.sidebar(), before);
    server.stop().await;
}

/// Only the ledger of the move can say how it ended. Without it both marks and the
/// guard of the old rows stay, and folders and drafts say why they are not there.
#[tokio::test(flavor = "multi_thread")]
async fn an_open_move_without_its_ledger_leaves_the_library_unavailable() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let before = seed(dir).await;
    let server = Server::start(dir).await;
    move_all_to(&server.store, &server.home, dir).await.unwrap();
    // The process ended after the commits and before the last marks.
    for statement in [
        "UPDATE workspace_item_order SET value='[\"moving\"]' WHERE owner_user_id='matrix.library'",
        "INSERT INTO agent_api_operations
             (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
             VALUES('matrix.moved','','library','moving',0)",
    ] {
        server.store.execute_for_test(statement).await.unwrap();
    }
    server.stop().await;
    let old = old_rows(dir);
    let marks = || {
        let main = dir.join("main.sqlite");
        let side = "SELECT request_hash FROM agent_api_operations
            WHERE owner_user_id='matrix.moved' AND operation_id='library'";
        [
            rows(&main, "SELECT state FROM library_moved"),
            rows(&main, side),
            mark(dir).into_iter().map(|mark| vec![mark]).collect(),
        ]
    };
    let open_move = marks();
    assert_eq!(open_move, [[["moved"]], [["moving"]], [[r#"["moving"]"#]]]);

    let (ledger, away) = (state(dir), dir.join("away"));
    std::fs::rename(&ledger, &away).unwrap();
    let refused = async || {
        let store = store(dir).await;
        store
            .locate_library(Some(ledger.clone()), None)
            .await
            .unwrap();
        assert!(store.library_lost().await.is_some());
        assert!(store.orders_lost().await.is_some());
        for error in [
            store.load_session_folders().await.unwrap_err(),
            store.draft_documents("alice").await.unwrap_err(),
            store.replace_session_folders(None, &[]).await.unwrap_err(),
        ] {
            let error = format!("{error:#}");
            assert!(
                error.starts_with("folders and drafts unavailable: "),
                "{error}"
            );
        }
        // The order is only a default one, and a new one replaces nothing.
        assert!(store.load_workspace_orders().await.unwrap().is_empty());
        let new = ["session:d".to_owned()];
        store.update_workspace_order("alice", &new).await.unwrap();
        assert_eq!(marks(), open_move);
        assert_eq!(old_rows(dir), old);
    };
    refused().await;
    // An empty ledger in its place says nothing either.
    let home = open(dir).await;
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop(home);
    gone(&runtime).await;
    refused().await;
    std::fs::write(ledger.join("home.sqlite3"), b"damaged".repeat(1000)).unwrap();
    refused().await;

    std::fs::remove_dir_all(&ledger).unwrap();
    std::fs::rename(&away, &ledger).unwrap();
    let server = Server::start(dir).await;
    assert_eq!(server.sidebar(), before);
    assert_eq!(mark(dir).as_deref(), Some(r#"["moved"]"#));
    assert!(server.store.library_lost().await.is_none());
    server.stop().await;
}

/// A move that ended before its commit leaves the library where it was.
#[tokio::test(flavor = "multi_thread")]
async fn a_library_move_that_never_reached_the_ledger_is_undone() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seed(dir).await;
    let server = Server::start(dir).await;
    // The tables are there before the mark is.
    let ledger = server.home.service.ledger().await.unwrap();
    let floor = floor_of(dir, ledger_format::LIBRARY);
    let commands = commands(&server.home.service);
    let home = state(dir);
    let moving = server
        .store
        .move_library_contents_for_test(&home, &ledger, &floor, commands);
    failing_at("after the library mark", moving)
        .await
        .unwrap_err();
    for statement in [
        "INSERT INTO library_moved (singleton,state) VALUES (1,'moved')",
        "INSERT INTO agent_api_operations
             (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms)
             VALUES('matrix.moved','','library','moving',0)",
    ] {
        server.store.execute_for_test(statement).await.unwrap();
    }
    drop(ledger);
    server.stop().await;
    let server = Server::start(dir).await;
    assert!(server.store.library_lost().await.is_none());
    assert!(server.store.library_home().await.unwrap().is_none());
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
async fn a_failed_move_can_be_repeated() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let before = seed(dir).await;
    let server = Server::start(dir).await;
    for point in ["after the mark", "before the ledger commit"] {
        let moving = move_to(&server.store, &server.home, dir);
        let error = failing_at(point, moving).await.unwrap_err();
        assert_eq!(error.to_string(), format!("failed {point}"));
        assert_eq!(mark(dir), None, "{point}");
        assert!(!server.store.library_is_home().await);
    }
    // The commit is done, so the move is, whatever happened after it.
    let moving = move_to(&server.store, &server.home, dir);
    failing_at("after the ledger commit", moving).await.unwrap();
    assert!(server.store.library_is_home().await);
    server.stop().await;
    let server = Server::start(dir).await;
    assert_eq!(server.sidebar(), before);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let server = Server::start(&dir).await;
    move_to(&server.store, &server.home, &dir).await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_the_orders_in_exactly_one_place() {
    use std::os::unix::process::ExitStatusExt as _;
    for (point, moved) in [
        ("after the mark", false),
        ("before the ledger commit", false),
        ("inside the ledger commit", false),
        ("after the ledger commit", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let before = seed(dir).await;
        let old = old_rows(dir);
        let (_, module) = module_path!().split_once("::").unwrap();
        let status = Process::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(KILL_AT, point)
            .stdout(Stdio::null())
            .status()
            .unwrap();
        assert_eq!(status.signal(), Some(9), "{point}: {status}");
        assert_eq!(mark(dir).unwrap(), r#"["moving"]"#, "{point}");
        assert_eq!(ledger_has_moved(dir), moved, "{point}");

        let server = Server::start(dir).await;
        assert_eq!(server.sidebar(), before, "{point}");
        assert_eq!(mark(dir).is_some(), moved, "{point}");
        server.reorder("alice", "edit".into(), &["session:d".to_owned()]);
        server.flushed().await;
        assert_eq!(old_rows(dir) == old, moved, "{point}");
        let edited = server.sidebar();
        move_to(&server.store, &server.home, dir).await.unwrap();
        server.stop().await;
        let server = Server::start(dir).await;
        assert_eq!(server.sidebar(), edited, "{point}");
        assert_eq!(mark(dir).unwrap(), r#"["moved"]"#, "{point}");
        server.stop().await;
    }
}

/// Prints counts, digests and times only. The rows are private, so no
/// assertion may show them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn real_orders_move_unchanged() {
    let copy = std::env::var(COPY).expect(COPY);
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let first = store(&dir).await;
    let source = rows(
        Path::new(&copy),
        "SELECT owner_user_id,value FROM workspace_item_order ORDER BY 1",
    );
    let mut sessions: Vec<_> = rows(
        Path::new(&copy),
        "SELECT id FROM sessions ORDER BY position IS NULL,position,created_at_ms",
    )
    .concat();
    {
        // Only identity, position and time are real; everything else is made up.
        let db = Connection::open(dir.join("main.sqlite")).unwrap();
        db.execute("ATTACH ? AS real", [&copy]).unwrap();
        db.execute_batch(
            "BEGIN;
             INSERT INTO main.machines(id,display_name,connection_mode,platform,architecture)
                 VALUES ('local','Local','outbound_wss','linux','x86_64');
             INSERT INTO main.workspace_item_order SELECT * FROM real.workspace_item_order;
             INSERT INTO main.sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,position,created_at_ms,updated_at_ms)
                 SELECT id,'codex','local','/tmp','t','web','exited',0,position,created_at_ms,created_at_ms FROM real.sessions;
             COMMIT;",
        )
        .unwrap();
    }
    let digest = |value: &Value| hex_sha256(value.to_string().as_bytes());
    let restored = async |store: &Store| {
        let index = store.load_restore_index().await.unwrap();
        let ids: Vec<_> = index.into_iter().map(|row| row.meta.id).collect();
        json!([ids, store.load_workspace_orders().await.unwrap()])
    };
    first.locate_library(Some(state(&dir)), None).await.unwrap();
    let before = restored(&first).await;
    let ids: Vec<String> = serde_json::from_value(before[0].clone()).unwrap();
    assert!(ids == sessions, "today's order differs from the copy");
    println!("sessions {} answers {}", ids.len(), digest(&before));
    let home = open(&dir).await;
    let started = Instant::now();
    move_to(&first, &home, &dir).await.unwrap();
    println!("moved in {:?}", started.elapsed());
    assert!(
        restored(&first).await == before,
        "the move changed an order"
    );
    let stored = rows(
        &state(&dir).join("home.sqlite3"),
        "SELECT owner,value FROM core_library_orders WHERE list='workspace' ORDER BY 1",
    );
    assert!(stored == source, "the ledger differs");
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    drop((first, home));
    gone(&runtime).await;

    let next = store(&dir).await;
    next.locate_library(Some(state(&dir)), None).await.unwrap();
    assert!(
        restored(&next).await == before,
        "a restart changed an order"
    );
    let home = open(&dir).await;
    super::start(Some(&next), &home.service, &Hub::new()).await;
    sessions.reverse();
    let started = Instant::now();
    next.update_session_order(&sessions).await.unwrap();
    println!("reordered in {:?}", started.elapsed());
    assert!(next.settle_library().await);
    let answer = restored(&next).await;
    assert!(answer[0] == json!(sessions) && answer[1] == before[1]);
    println!("done {}", digest(&answer));
}
