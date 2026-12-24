//! The move that a person asks for and the next start carries out, through the
//! start of the Controller itself.
use std::{collections::BTreeMap, os::unix::process::ExitStatusExt as _};

use super::{
    import::{TABLES, library},
    startup::args,
    trash::{alice, trash_today, twins},
    *,
};
use crate::{
    core_security::ControllerLock,
    plugin_dir::PluginDir,
    server::{
        RuntimeHealth, open_persistence, persistence_lifetime::PersistenceLifetime,
        provider_accounts,
    },
    service_identity,
    store::{
        DomainPlace::{self, Home, Main},
        draft_documents::{DraftArchiveOptions, DraftChange, DraftKind, DraftMutation},
        fixtures::leave_one_connection,
        library::{
            import::Library,
            marks::{self, Mark},
            switch::{Asked, Counts, Step},
        },
        preferences::faults::failing_at,
    },
};

const REFUSED: &str = "rollback_release_unverified";

/// What a start of the Controller opens, up to the actors of the Home.
struct Controller {
    hub: Hub,
    store: Store,
    home: OpenedHomeAdmission,
    lifetime: PersistenceLifetime,
    runtime: OwnRuntime,
}

/// What a start leaves running holds the Store, and with it the lock of the
/// Home, until the process ends. So each start has a runtime that can end.
struct OwnRuntime(Option<tokio::runtime::Runtime>);

impl Drop for OwnRuntime {
    fn drop(&mut self) {
        if let Some(runtime) = self.0.take() {
            runtime.shutdown_background();
        }
    }
}

async fn start(dir: &Path) -> Controller {
    start_failing(dir, None).await
}

async fn start_failing(dir: &Path, point: Option<&'static str>) -> Controller {
    let dir = dir.to_owned();
    let start = move || {
        let runtime = tokio::runtime::Runtime::new().unwrap();
        let mut server = runtime.block_on(async {
            let start = Box::pin(started(&dir));
            match point {
                None => start.await,
                Some(point) => failing_at(point, start).await,
            }
        });
        server.runtime = OwnRuntime(Some(runtime));
        server
    };
    tokio::task::spawn_blocking(start).await.unwrap()
}

async fn started(dir: &Path) -> Controller {
    let mut args = args(dir);
    args.ledger_reader_floor = Some(dir.join("library-floor.json"));
    std::fs::create_dir_all(&args.data_dir).unwrap();
    let plugins = PluginDir::open(&args.data_dir).unwrap();
    let mut lifetime = PersistenceLifetime::default();
    lifetime.install_lock(ControllerLock::acquire(&plugins).unwrap());
    let identity = service_identity::load_or_create(&args.data_dir).unwrap();
    let auth = provider_accounts::retirement::open_provider_auth(&args.data_dir).unwrap();
    let health = Arc::new(RuntimeHealth::default());
    let opened = open_persistence(
        &args,
        None,
        &plugins,
        (identity.as_str(), &auth),
        None,
        &health,
        &mut lifetime,
    );
    let opened = Box::pin(opened).await.unwrap();
    let (hub, store) = (opened.hub, opened.store.unwrap());
    // Also after a refused or broken move: its writer has closed.
    let home = open(dir).await;
    super::super::start(Some(&store), &home.service, &hub).await;
    Controller {
        hub,
        store,
        home,
        lifetime,
        runtime: OwnRuntime(None),
    }
}

impl Controller {
    async fn stop(self) {
        let Self {
            hub,
            store,
            home,
            mut lifetime,
            mut runtime,
        } = self;
        settle(Some(&store), &hub).await;
        let home_runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        lifetime.finish(Ok(())).await.unwrap();
        drop((hub, store, home, lifetime));
        let runtime = runtime.0.take().unwrap();
        let end = move || runtime.shutdown_timeout(Duration::from_secs(10));
        tokio::task::spawn_blocking(end).await.unwrap();
        gone(&home_runtime).await;
    }

    async fn ask(&self, to: DomainPlace) -> Result<()> {
        self.store.ask_library(to).await
    }

    async fn asked(&self) -> Asked {
        self.store.library_asked().await.unwrap().unwrap()
    }

    async fn flushed(&self) {
        assert!(self.hub.store_barrier().unwrap().await.unwrap().unwrap());
    }

    fn rename(&self, id: &str, name: &str) {
        let args = json!({"id": "x", "name": name});
        self.hub
            .sync_apply_as(&alice(), "folders", id.into(), "rename", &args)
            .unwrap();
        arrange(&self.hub, id);
    }

    async fn draft(&self, id: &str, change: DraftChange, expected_revision: i64) {
        draft(&self.store, id, change, expected_revision).await;
    }

    /// Everything a user sees of the library.
    async fn seen(&self) -> Value {
        let sessions: Vec<_> = self
            .hub
            .session_list()
            .into_iter()
            .map(|meta| json!([meta.id, meta.trashed_at_ms, meta.trash_kept]))
            .collect();
        json!([
            self.hub.sync_value("folders"),
            self.hub.sync_value("order"),
            self.hub.sync_value("workspace-order"),
            sessions,
            self.store.draft_documents("alice").await.unwrap(),
        ])
    }
}

/// Put another session first, and everything else behind it.
fn arrange(hub: &Hub, id: &str) {
    let first = ["a", "c", "d"][id.len() % 3];
    let args = json!({"order": [first, "f"]});
    hub.sync_apply("order", format!("{id}-o"), "reorder", &args)
        .unwrap();
    let args = json!({"order": [format!("session:{first}"), "session:f"]});
    hub.sync_apply_as(
        &alice(),
        "workspace-order",
        format!("{id}-w"),
        "reorder",
        &args,
    )
    .unwrap();
}

async fn draft(store: &Store, id: &str, change: DraftChange, expected_revision: i64) {
    let mutation = DraftMutation {
        operation_id: format!("{id}-{expected_revision}"),
        document_id: id.into(),
        expected_revision,
        change,
    };
    let options = DraftArchiveOptions::default();
    let changed = store.mutate_draft_document_with_options("alice", &mutation, &[], &options);
    Box::pin(changed).await.unwrap();
}

fn new_draft(body: &str) -> DraftChange {
    DraftChange::Create {
        kind: DraftKind::Document,
        title: "Draft".into(),
        parent_id: Some("x".into()),
        body: body.into(),
        attachments: Vec::new(),
        trashed: false,
        source_session_id: None,
    }
}

/// A Home with folders, drafts and sessions in the Trash.
async fn seeded(dir: &Path) {
    let old = tempfile::tempdir().unwrap();
    twins(old.path(), dir).await;
    let server = Server::start(dir).await;
    let sessions = ["b".to_owned(), "e".to_owned()];
    trash_today(&server, &[], &sessions, 7).await.unwrap();
    server.flushed().await;
    server.stop().await;
    // A real start refuses running sessions without an account.
    main_store(dir, "UPDATE sessions SET status='exited'");
    floor_of(dir, ledger_format::LIBRARY_ORDERS);
    let first = start(dir).await;
    first.draft("d1", new_draft("one"), 0).await;
    first.draft("d2", new_draft("two"), 0).await;
    first.draft("d2", DraftChange::Trash, 1).await;
    first.stop().await;
}

fn epoch(dir: &Path) -> String {
    let query = "SELECT CAST(epoch AS TEXT) FROM home";
    rows(&state(dir).join("home.sqlite3"), query)
        .concat()
        .concat()
}

fn main_store(dir: &Path, sql: &str) {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.execute_batch(sql).unwrap();
}

/// There and back, each by the next start only, with changes in between.
#[tokio::test(flavor = "multi_thread")]
async fn the_next_start_moves_what_was_asked_for_and_nothing_else_does() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seeded(dir).await;
    for (round, to) in [Home, Main, Home, Main].into_iter().enumerate() {
        let from = if to == Home { Main } else { Home };
        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, from);
        // The host still activates a release that cannot read it.
        if to == Home {
            floor_of(dir, ledger_format::LIBRARY - 1);
            let refused = server.ask(to).await.unwrap_err();
            assert_eq!(refused.to_string(), REFUSED);
            floor_of(dir, ledger_format::LIBRARY_ORDERS);
        }
        // The orders go with the first move and stay there.
        assert_eq!(server.store.library_is_home().await, round > 0);
        server.ask(to).await.unwrap();
        server.ask(from).await.unwrap();
        let left = server.store.library_asked().await.unwrap();
        assert!(left.is_none(), "{left:?}");
        server.ask(to).await.unwrap();
        server.ask(to).await.unwrap();
        let waiting = server.asked().await;
        assert_eq!((waiting.to, waiting.step), (to, Step::Waiting));
        assert!(waiting.counts.folders == 3 && waiting.counts.trashed_sessions == 3);
        assert!(waiting.counts.documents >= 2);
        // It goes on where it is, and later changes come along.
        assert_eq!(server.store.library_place().await, from);
        server.rename(&format!("before-{round}"), &format!("Before {round}"));
        server
            .draft(&format!("n{round}"), new_draft("new"), 0)
            .await;
        server.flushed().await;
        let before = server.seen().await;
        server.stop().await;
        let opened: i64 = epoch(dir).parse().unwrap();

        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, to);
        assert!(server.store.library_is_home().await);
        assert_eq!(server.seen().await, before);
        let done = server.asked().await;
        assert_eq!((done.to, done.step), (to, Step::Done), "{done:?}");
        assert!(done.took_ms.is_some() && done.reason.is_none());
        let more = Counts {
            documents: waiting.counts.documents + 1,
            versions: done.counts.versions,
            operations: waiting.counts.operations + 1,
            ..waiting.counts
        };
        assert_eq!(done.counts, more);
        // The move was no start of the Home.
        assert_eq!(epoch(dir).parse::<i64>().unwrap(), opened + 1);
        server.rename(&format!("after-{round}"), &format!("After {round}"));
        server.flushed().await;
        let before = server.seen().await;
        server.stop().await;
        // It is done once.
        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, to);
        assert_eq!(server.seen().await, before);
        assert_eq!(server.asked().await, done);
        server.stop().await;
    }
}

/// The start goes on with the library where it is, says why, and the next one
/// tries again.
#[tokio::test(flavor = "multi_thread")]
async fn a_refused_move_holds_up_no_start() {
    const OPEN: &str = "INSERT INTO session_draft_transfers
        (transfer_id,session_id,record,answered_at_ms) VALUES ('t','a','{}',1)";
    const ENDED: &str = "UPDATE session_draft_transfers SET ended_at_ms=2";
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seeded(dir).await;
    // An open move of a draft refuses the question.
    main_store(dir, OPEN);
    let server = start(dir).await;
    let refused = server.ask(Home).await.unwrap_err().to_string();
    assert!(refused.contains("0 sessions, 1 drafts"), "{refused}");
    assert!(server.store.library_asked().await.unwrap().is_none());
    let before = server.seen().await;
    server.stop().await;
    // And one that began after the question refuses the move.
    main_store(dir, ENDED);
    let server = start(dir).await;
    server.ask(Home).await.unwrap();
    server.stop().await;
    let refused = async |expected: &str| {
        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, Main);
        assert!(server.store.library_fence().await.unwrap().is_none());
        let asked = server.asked().await;
        assert_eq!(asked.step, Step::Refused);
        let reason = asked.reason.unwrap();
        assert!(reason.contains(expected), "{reason}");
        assert_eq!(server.seen().await, before);
        server.stop().await;
    };
    main_store(dir, "UPDATE session_draft_transfers SET ended_at_ms=NULL");
    refused("0 sessions, 1 drafts").await;
    main_store(dir, ENDED);
    // The host still activates a release that cannot read it.
    floor_of(dir, ledger_format::LIBRARY - 1);
    refused(REFUSED).await;
    floor_of(dir, ledger_format::LIBRARY_ORDERS);
    // The ledger of a backup, which no start has admitted.
    let ledger = state(dir).join("home.sqlite3");
    let id = |id: i64| {
        let db = Connection::open(&ledger).unwrap();
        db.pragma_update(None, "application_id", id).unwrap();
    };
    id(crate::file_origin::SNAPSHOT_ID);
    let store = store(dir).await;
    let floor = dir.join("library-floor.json");
    store
        .locate_library(Some(state(dir)), Some(floor))
        .await
        .unwrap();
    store.move_asked_library().await;
    assert_eq!(store.library_place().await, Main);
    let reason = store.library_asked().await.unwrap().unwrap().reason;
    assert!(reason.unwrap().contains("put back from a backup"));
    drop(store);
    id(0);
    let server = start(dir).await;
    assert_eq!(server.store.library_place().await, Home);
    assert_eq!(server.asked().await.step, Step::Done);
    assert_eq!(server.seen().await, before);
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    start(&dir).await;
}

fn kill(dir: &Path, point: &str) {
    let (_, module) = module_path!().split_once("::").unwrap();
    let ended = Process::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, point)
        .output()
        .unwrap();
    let said = String::from_utf8_lossy(&ended.stderr);
    assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");
}

const THERE: [(&str, bool); 7] = [
    ("after the note", false),
    ("after the library mark", false),
    ("inside the library commit", false),
    ("before the answer is noted", true),
    // The orders follow in the same start.
    ("after the mark", true),
    ("inside the ledger commit", true),
    ("after the ledger commit", true),
];
const BACK: [(&str, bool); 5] = [
    ("after the note", false),
    ("inside the way back", false),
    ("after the library is back", true),
    ("after the ledger is cleared", true),
    ("before the answer is noted", true),
];

/// The next start serves every row from one side. It does not try again by
/// itself, so no start can end in the same way for ever.
#[tokio::test(flavor = "multi_thread")]
async fn a_start_killed_at_any_step_is_followed_by_one_that_serves() {
    let there = THERE.map(|(point, arrived)| (Home, point, arrived));
    let back = BACK.map(|(point, arrived)| (Main, point, arrived));
    for (to, point, arrived) in there.into_iter().chain(back) {
        let case = format!("{to:?}: {point}");
        let from = if to == Home { Main } else { Home };
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        seeded(dir).await;
        if to == Main {
            let server = start(dir).await;
            server.ask(Home).await.unwrap();
            server.stop().await;
        }
        let server = start(dir).await;
        server.ask(to).await.unwrap();
        let before = server.seen().await;
        server.stop().await;
        kill(dir, point);

        for _ in 0..2 {
            let server = start(dir).await;
            let place = if arrived { to } else { from };
            assert_eq!(server.store.library_place().await, place, "{case}");
            assert_eq!(server.seen().await, before, "{case}");
            let step = if arrived { Step::Done } else { Step::Stopped };
            assert_eq!(server.asked().await.step, step, "{case}");
            server.stop().await;
        }
        let server = start(dir).await;
        // Changes are taken, and a person can ask again.
        server.rename("later", "Later");
        server.draft("later", new_draft("later"), 0).await;
        server.flushed().await;
        server.ask(to).await.unwrap();
        let before = server.seen().await;
        server.stop().await;
        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, to, "{case}");
        assert_eq!(server.seen().await, before, "{case}");
        server.stop().await;
    }
}

/// A step that asks the main Store while it holds a transaction there would
/// wait for a connection that never comes.
#[tokio::test(flavor = "multi_thread")]
async fn one_connection_is_enough_for_a_move_a_change_and_the_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seeded(dir).await;
    for (round, to) in [Home, Main].into_iter().enumerate() {
        let begun = Instant::now();
        let server = Server::start(dir).await;
        let floor = dir.join("library-floor.json");
        let taken = leave_one_connection(&server.store).await;
        // Any change of a user, on the side where it is.
        let id = format!("one-{round}");
        let args = json!({"id": "x", "name": id});
        server
            .hub
            .sync_apply_as(&alice(), "folders", id.clone(), "rename", &args)
            .unwrap();
        arrange(&server.hub, &id);
        draft(&server.store, &id, new_draft("one"), 0).await;
        draft(&server.store, &id, DraftChange::Trash, 1).await;
        let sessions = [["c", "d"][round].to_owned()];
        trash_today(&server, &[], &sessions, 9).await.unwrap();
        server.flushed().await;
        server.hub.restore_items(&alice(), &[], &sessions).unwrap();
        server.flushed().await;
        drop(taken);
        server.stop().await;

        let store = store(dir).await;
        store
            .locate_library(Some(state(dir)), Some(floor))
            .await
            .unwrap();
        let taken = leave_one_connection(&store).await;
        store.ask_library(to).await.unwrap();
        store.move_asked_library().await;
        let asked = store.library_asked().await.unwrap().unwrap();
        assert_eq!(asked.step, Step::Done, "{asked:?}");
        assert_eq!(store.library_place().await, to);
        let home = open(dir).await;
        super::super::start(Some(&store), &home.service, &Hub::new()).await;
        assert!(store.library_is_home().await, "the orders follow");
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((taken, store, home));
        gone(&runtime).await;
        // The Store gives up a connection only after much longer.
        assert!(begun.elapsed() < Duration::from_secs(12));
    }
}

/// An error instead of a crash: this very start goes on.
#[tokio::test(flavor = "multi_thread")]
async fn a_failed_step_leaves_one_side_that_serves_this_start() {
    for (to, point, arrived) in [
        (Home, "after the library mark", false),
        (Main, "inside the way back", false),
        (Main, "after the library is back", true),
        (Main, "after the ledger is cleared", true),
    ] {
        let from = if to == Home { Main } else { Home };
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        seeded(dir).await;
        if to == Main {
            let server = start(dir).await;
            server.ask(Home).await.unwrap();
            server.stop().await;
        }
        let server = start(dir).await;
        server.ask(to).await.unwrap();
        let before = server.seen().await;
        server.stop().await;
        let server = start_failing(dir, Some(point)).await;
        let place = if arrived { to } else { from };
        assert_eq!(server.store.library_place().await, place, "{point}");
        assert_eq!(server.seen().await, before, "{point}");
        let step = if arrived { Step::Done } else { Step::Refused };
        assert_eq!(server.asked().await.step, step, "{point}");
        server.stop().await;
        // Refused is tried once more by the next start.
        let server = start(dir).await;
        assert_eq!(server.store.library_place().await, to, "{point}");
        assert_eq!(server.seen().await, before, "{point}");
        server.rename("later", "Later");
        server.flushed().await;
        server.stop().await;
    }
}

/// Of the sessions, only ID, folder, position and the two times are real.
fn fill(dir: &Path, copy: &str) {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.execute("ATTACH ? AS real", [copy]).unwrap();
    db.execute_batch(
        "BEGIN;
         INSERT INTO main.machines(id,display_name,connection_mode,platform,architecture)
             VALUES ('local','Local','outbound_wss','linux','x86_64');
         INSERT INTO main.sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,
                 folder_id,position,trashed_at_ms,created_at_ms,updated_at_ms)
             SELECT id,'codex','local','/tmp','t','web','exited',0,
                 folder_id,position,trashed_at_ms,created_at_ms,created_at_ms FROM real.sessions;",
    )
    .unwrap();
    for table in TABLES
        .iter()
        .chain(&["folder_trash_only_receipts", "workspace_item_order"])
    {
        let mut columns = db
            .prepare("SELECT name FROM pragma_table_info(?,'real')")
            .unwrap();
        let columns = columns.query_map([table], |row| row.get::<_, String>(0));
        let columns: Vec<_> = columns.unwrap().map(Result::unwrap).collect();
        assert!(!columns.is_empty(), "{table} is not in the copy");
        let columns = columns.join(",");
        let copied = db.execute(
            &format!("INSERT INTO main.{table}({columns}) SELECT {columns} FROM real.{table}"),
            [],
        );
        assert!(copied.is_ok(), "a row was not copied");
    }
    db.execute_batch("COMMIT").unwrap();
}

/// How many strings there are.
fn names(value: &Value) -> usize {
    match value {
        Value::String(_) => 1,
        Value::Array(list) => list.iter().map(names).sum(),
        Value::Object(map) => map.values().map(names).sum(),
        _ => 0,
    }
}

/// Trash marks of the main Store.
fn main_marks(dir: &Path) -> BTreeMap<String, i64> {
    let query = "SELECT id,CAST(trashed_at_ms AS TEXT) FROM sessions
        WHERE trashed_at_ms IS NOT NULL AND deleted_at_ms IS NULL";
    rows(&dir.join("main.sqlite"), query)
        .into_iter()
        .map(|row| (row[0].clone(), row[1].parse().unwrap()))
        .collect()
}

async fn in_ledger(server: &Controller) -> (Library, BTreeMap<String, Mark>) {
    let ledger = server.home.service.ledger().await.unwrap();
    // The first move there makes the tables.
    let made = |db: &Connection| {
        let query = "SELECT count(*) FROM sqlite_schema WHERE name='core_library_folders'";
        Ok(db.query_row(query, [], |row| row.get::<_, i64>(0))? == 1)
    };
    if !ledger.read(made).unwrap() {
        return Default::default();
    }
    (
        ledger.read(library).unwrap(),
        ledger.read(marks::read).unwrap(),
    )
}

fn copy_file(path: &Path, to: &Path) {
    let extension = path.extension().and_then(|extension| extension.to_str());
    match extension {
        Some("sqlite" | "sqlite3") => {
            let source = Connection::open(path).unwrap();
            let copy = to.display().to_string();
            source.execute("VACUUM INTO ?", [copy]).unwrap();
            let mode = std::fs::metadata(path).unwrap().permissions();
            std::fs::set_permissions(to, mode).unwrap();
        }
        Some("sqlite-wal" | "sqlite-shm" | "sqlite3-wal" | "sqlite3-shm") => {}
        _ => {
            std::fs::copy(path, to).unwrap();
        }
    }
}

/// Each database with everything that is still in its WAL.
fn copy_files(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    // A start refuses directories that others can read.
    let mode = std::fs::metadata(from).unwrap().permissions();
    std::fs::set_permissions(to, mode).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let (path, to) = (entry.path(), to.join(entry.file_name()));
        if entry.file_type().unwrap().is_dir() {
            copy_files(&path, &to);
        } else {
            copy_file(&path, &to);
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn real_rows_move_there_and_back_by_a_start() {
    let copy = std::env::var(COPY).expect(COPY);
    let root = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    Box::pin(rehearse(&copy, &root, 5)).await;
}

/// The same with made-up rows, so that it is not first tried on real ones.
#[tokio::test(flavor = "multi_thread")]
async fn the_rehearsal_finds_made_up_rows_equal() {
    let (source, root) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    seeded(source.path()).await;
    let copy = source.path().join("main.sqlite");
    Box::pin(rehearse(copy.to_str().unwrap(), root.path(), 1)).await;
}

/// Prints counts and times only. The rows can be private, so no assertion may
/// show them.
async fn rehearse(copy: &str, root: &Path, rounds: usize) {
    let asked_there = root.join("there");
    std::fs::create_dir(&asked_there).unwrap();
    drop(store(&asked_there).await);
    fill(&asked_there, copy);
    floor_of(&asked_there, ledger_format::LIBRARY_ORDERS);
    let begun = Instant::now();
    let server = start(&asked_there).await;
    println!("first start {} ms", begun.elapsed().as_millis());
    let source = server.store.main_library().await.unwrap();
    let orders = |hub: &Hub| ["order", "workspace-order"].map(|list| hub.sync_value(list));
    let source_orders = orders(&server.hub);
    println!(
        "orders {} {}",
        names(&source_orders[0]),
        names(&source_orders[1])
    );
    let trashed = main_marks(&asked_there);
    server.stop().await;
    for n in 0..3 {
        let begun = Instant::now();
        let server = start(&asked_there).await;
        println!("plain start {n}: {} ms", begun.elapsed().as_millis());
        server.stop().await;
    }
    let server = start(&asked_there).await;
    let begun = Instant::now();
    assert!(server.ask(Home).await.is_ok(), "the question was refused");
    println!("asked in {} ms", begun.elapsed().as_millis());
    println!("counts {}", json!(server.asked().await.counts));
    server.stop().await;

    let equal = async |dir: &Path, server: &Controller| {
        if server.store.library_place().await == Main {
            let main = server.store.main_library().await.unwrap();
            assert!(main == source, "a row differs in the main Store");
            let (left, marks) = in_ledger(server).await;
            assert!(left == Library::default(), "the ledger was not cleared");
            assert!(marks.is_empty(), "a mark is left in the ledger");
        } else {
            let (ledger, marks) = in_ledger(server).await;
            assert!(ledger == source, "a row differs in the ledger");
            assert!(marks.values().all(|mark| !mark.kept), "a session is kept");
            let marks: BTreeMap<_, _> = marks.into_iter().map(|(id, m)| (id, m.at_ms)).collect();
            assert!(marks == trashed, "a Trash mark differs in the ledger");
        }
        assert!(main_marks(dir) == trashed, "a Trash mark differs");
        let folders = server.store.load_session_folders().await.unwrap().len();
        assert!(folders == source.folders.folders.len(), "a folder is lost");
        assert!(orders(&server.hub) == source_orders, "an order differs");
    };
    let asked_back = root.join("back");
    for n in 0..rounds {
        let dir = root.join(format!("round-{n}"));
        copy_files(&asked_there, &dir);
        for to in [Home, Main] {
            let begun = Instant::now();
            let server = start(&dir).await;
            let whole = begun.elapsed().as_millis();
            let asked = server.asked().await;
            assert!(asked.step == Step::Done, "the move was refused");
            assert!(server.store.library_place().await == to, "not there");
            assert!(server.store.library_is_home().await, "the orders stayed");
            println!(
                "round {n} to {to:?}: move {} ms, start {whole} ms",
                asked.took_ms.unwrap()
            );
            equal(&dir, &server).await;
            if to == Home {
                assert!(server.ask(Main).await.is_ok(), "the way back was refused");
            }
            server.stop().await;
            if to == Home && n == 0 {
                copy_files(&dir, &asked_back);
            }
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }
    println!("equal there and back");

    let there = THERE.map(|(point, arrived)| (Home, &asked_there, point, arrived));
    let back = BACK.map(|(point, arrived)| (Main, &asked_back, point, arrived));
    for (to, from, point, arrived) in there.into_iter().chain(back) {
        let dir = root.join("killed");
        copy_files(from, &dir);
        kill(&dir, point);
        let begun = Instant::now();
        let server = start(&dir).await;
        let whole = begun.elapsed().as_millis();
        assert!(
            (server.store.library_place().await == to) == arrived,
            "the wrong side after a kill"
        );
        equal(&dir, &server).await;
        if !arrived {
            assert!(server.ask(to).await.is_ok(), "asking again was refused");
        }
        server.stop().await;
        let server = start(&dir).await;
        assert!(server.store.library_place().await == to, "not there");
        equal(&dir, &server).await;
        server.stop().await;
        println!("killed to {to:?} {point}: next start {whole} ms, equal");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    // The main Store from another time: some are out of the Trash there.
    main_store(
        &asked_back,
        "DELETE FROM agent_api_operations WHERE operation_id='library.asked';
         UPDATE sessions SET trashed_at_ms=NULL
             WHERE id IN (SELECT id FROM sessions WHERE trashed_at_ms IS NOT NULL ORDER BY id
                 LIMIT (SELECT (count(*)+2)/3 FROM sessions WHERE trashed_at_ms IS NOT NULL));",
    );
    let out = trashed.len() - main_marks(&asked_back).len();
    let server = start(&asked_back).await;
    let (_, marks) = in_ledger(&server).await;
    let kept = marks.values().filter(|mark| mark.kept).count();
    assert!(out > 0 && kept == out, "not all are kept");
    assert!(
        main_marks(&asked_back) == trashed,
        "a mark was not repaired"
    );
    println!(
        "marks {}, taken out {out}, repaired and kept {kept}",
        marks.len()
    );
    // They stay kept on the way back.
    assert!(server.ask(Main).await.is_ok(), "the way back was refused");
    server.stop().await;
    let server = start(&asked_back).await;
    assert!(server.store.library_place().await == Main, "not there");
    let shown = server.hub.session_list().into_iter();
    assert!(
        shown.filter(|meta| meta.trash_kept).count() == kept,
        "a session is no longer kept"
    );
    println!("kept after the way back {kept}");
    server.stop().await;
}
