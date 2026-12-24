//! The move that a person asks for and the next start carries out, through the
//! start of the Controller itself.
use std::os::unix::process::ExitStatusExt as _;

use super::{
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
        library::switch::{Asked, Counts, LATER_RELEASE, Step},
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
}

/// The start of the later release that writes the format.
async fn start(dir: &Path) -> Controller {
    Box::pin(LATER_RELEASE.scope((), started(dir))).await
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
    }
}

impl Controller {
    async fn stop(mut self) {
        settle(Some(&self.store), &self.hub).await;
        let runtime = Arc::downgrade(&self.home.runtime().unwrap());
        self.home.shutdown().await.unwrap();
        self.lifetime.finish(Ok(())).await.unwrap();
        drop(self);
        gone(&runtime).await;
    }

    async fn ask(&self, to: DomainPlace) -> Result<()> {
        LATER_RELEASE.scope((), self.store.ask_library(to)).await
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
    }

    async fn draft(&self, id: &str, change: DraftChange, expected_revision: i64) {
        let mutation = DraftMutation {
            operation_id: format!("{id}-{expected_revision}"),
            document_id: id.into(),
            expected_revision,
            change,
        };
        let options = DraftArchiveOptions::default();
        let changed =
            self.store
                .mutate_draft_document_with_options("alice", &mutation, &[], &options);
        Box::pin(changed).await.unwrap();
    }

    /// Everything a user sees of the library.
    async fn seen(&self) -> Value {
        let mut sessions: Vec<_> = self
            .hub
            .session_list()
            .into_iter()
            .map(|meta| json!([meta.id, meta.trashed_at_ms, meta.trash_kept]))
            .collect();
        sessions.sort_by_key(Value::to_string);
        json!([
            self.hub.sync_value("folders"),
            sessions,
            self.store.draft_documents("alice").await.unwrap(),
        ])
    }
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
    floor_of(dir, ledger_format::LIBRARY);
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
        // Without this release's permission, or with the wish taken back.
        if to == Home {
            let refused = server.store.ask_library(to).await.unwrap_err();
            assert_eq!(refused.to_string(), REFUSED);
        }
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
    floor_of(dir, ledger_format::LIBRARY);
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
    LATER_RELEASE.scope((), store.move_asked_library()).await;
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

/// This release has no permission, also not for a question of a later one.
#[tokio::test(flavor = "multi_thread")]
async fn this_release_moves_nothing_there() {
    assert!(!ledger_format::WRITES.contains(&ledger_format::LIBRARY));
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    seeded(dir).await;
    let server = start(dir).await;
    server.ask(Home).await.unwrap();
    server.stop().await;
    let server = Box::pin(started(dir)).await;
    assert_eq!(server.store.library_place().await, Main);
    assert_eq!(server.asked().await.reason.unwrap(), REFUSED);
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

const THERE: [(&str, bool); 4] = [
    ("after the note", false),
    ("after the library mark", false),
    ("inside the library commit", false),
    ("before the answer is noted", true),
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
        let server = failing_at(point, start(dir)).await;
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
