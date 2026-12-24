//! The import of folders, places, drafts and receipts in one commit.
use super::{
    folder_only::{Pair, actor, new_draft, route, with_routes},
    *,
};
use crate::actor_ledger::{Ledger, WriteClass};
use crate::session_folders::SessionFolder;
use crate::store::{
    ProductUser,
    draft_documents::{DraftChange, DraftDocument, DraftMutation, DraftResult, PurgeDraftTarget},
    fixtures::session,
    library::{documents::live_heads, folder_only::Undo, import::Library},
};

pub(super) fn library(db: &Connection) -> Result<Library> {
    Library::read(db)
}

#[tokio::test(flavor = "multi_thread")]
async fn the_library_is_imported_once_as_a_whole_and_an_undo_still_works() {
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut pair = Pair::new(old.path(), new.path()).await;
    for (owner, id) in [("alice", "da"), ("bob", "db")] {
        assert!(pair.draft(owner, id, 0, new_draft("shared")).await);
    }
    pair.close().await;

    // The server of today, before the switch.
    let dir = old.path();
    let (server, routes) = with_routes(dir).await;
    let all = actor(Some("alice"), true);
    let trashed = route(&routes, &all, "shared", None).await.unwrap();
    server.flushed().await;
    let (store, home) = (&server.store, &server.home);
    let ledger = home.service.ledger().await.unwrap();
    let main = store.main_library().await.unwrap();

    // This release does not write the format, and an old one may still start.
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let refused = store.import_library(&ledger, &allowed).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    let older = floor_of(new.path(), ledger_format::LIBRARY - 1);
    let refused = store.import_library_for_test(&ledger, &older).await;
    assert_eq!(
        refused.unwrap_err().to_string(),
        "rollback_release_unverified"
    );
    assert_eq!(ledger_format::inspect(&state(dir)), LedgerState::Unused);

    let orphans = store.import_library_for_test(&ledger, &allowed).await;
    assert_eq!(orphans.unwrap(), [""; 0]);
    assert_eq!(ledger.read(library).unwrap(), main);
    // No release that cannot read it starts on it.
    let used = ledger_format::inspect(&state(dir));
    if ledger_format::READER < ledger_format::LIBRARY {
        assert!(matches!(used, LedgerState::TooNew(_)), "{used:?}");
    }
    let again = store.import_library_for_test(&ledger, &allowed).await;
    let again = again.unwrap_err().to_string();
    assert!(again.contains("already has a library"), "{again}");
    assert_eq!(ledger.read(library).unwrap(), main);

    // The receipt of an earlier release brings the folder back.
    let receipt = trashed["receipt_id"].as_str().unwrap();
    let undo = Command::UndoFolderOnly(Undo {
        receipt: receipt.into(),
        user: Some("alice".into()),
        sees_all: true,
        caller: "alice".into(),
        folder: "shared".into(),
        sessions: vec!["s4".into()],
    });
    let undone = folders::command(home, "undo", undo).await.unwrap().unwrap();
    let drafts = undone["folder_only"]["drafts"].as_array().unwrap().len();
    let theirs = route(&routes, &all, "shared", Some(receipt)).await.unwrap();
    assert_eq!(theirs["restored_drafts"].as_array().unwrap().len(), drafts);
    assert_eq!(drafts, 2);
    server.flushed().await;
    assert_eq!(
        folders::timeless(folders::ledger_folders(home).await),
        folders::timeless(store.main_folders().await.unwrap())
    );
    let places = |heads: Vec<(String, DraftDocument)>| -> Vec<_> {
        let heads = heads.into_iter();
        heads
            .map(|(_, head)| (head.id, head.parent_id, head.revision))
            .collect()
    };
    let ours = places(ledger.read(live_heads).unwrap());
    let mut theirs = Vec::new();
    for owner in ["alice", "bob"] {
        let drafts = store.draft_documents(owner).await.unwrap().into_iter();
        theirs.extend(drafts.map(|draft| (owner.to_owned(), draft)));
    }
    assert_eq!(ours, places(theirs));
    drop((ledger, routes));
    server.stop().await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let (store, home) = (store(&dir).await, open(&dir).await);
    let ledger = home.service.ledger().await.unwrap();
    let allowed = floor_of(&dir, ledger_format::LIBRARY);
    let moved = store.import_library_for_test(&ledger, &allowed).await;
    moved.unwrap();
}

/// SIGKILL after every row and the mark, before the commit.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_import_stores_nothing_and_can_be_repeated() {
    use std::os::unix::process::ExitStatusExt as _;
    let (old, new) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
    let mut pair = Pair::new(old.path(), new.path()).await;
    assert!(pair.draft("alice", "da", 0, new_draft("shared")).await);
    pair.close().await;
    let dir = old.path();
    let (_, module) = module_path!().split_once("::").unwrap();
    let status = Process::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, "inside the library commit")
        .stdout(Stdio::null())
        .status()
        .unwrap();
    assert_eq!(status.signal(), Some(9), "{status}");

    assert_eq!(ledger_format::inspect(&state(dir)), LedgerState::Unused);
    let (store, home) = (store(dir).await, open(dir).await);
    let ledger = home.service.ledger().await.unwrap();
    assert_eq!(ledger.read(library).unwrap(), Library::default());
    let main = store.main_library().await.unwrap();
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let moved = store.import_library_for_test(&ledger, &allowed).await;
    moved.unwrap();
    assert_eq!(ledger.read(library).unwrap(), main);
    drop(ledger);
    home.shutdown().await.unwrap();
}

pub(super) const OWNER: &str = "aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa";

/// One row of every kind, written by today's Store.
pub(super) async fn filled(url: &str, dir: &Path) -> Store {
    let main = Store::connect(url, dir.join("artifacts")).await.unwrap();
    main.migrate().await.unwrap();
    let user = ProductUser {
        id: OWNER.into(),
        username: "owner".into(),
        password_algo: "none".into(),
        password_hash: "none".into(),
        created_at_ms: 1,
        updated_at_ms: 1,
        disabled_at_ms: None,
    };
    main.insert_user(&user).await.unwrap();
    for id in ["s0", "s1", "s2"] {
        main.insert_session(&session(id)).await.unwrap();
    }
    let folder = |id: &str, parent: Option<&str>, trashed_at_ms| SessionFolder {
        id: id.into(),
        owner_user_id: Some(OWNER.into()),
        name: format!("\u{e4} {id}"),
        parent: parent.map(Into::into),
        position: 3,
        project: Some("tmp".into()),
        defaults: Default::default(),
        trashed_at_ms,
    };
    let folders = [
        folder("f0", None, None),
        folder("f1", Some("f0"), None),
        folder("gone", None, Some(9)),
    ];
    let replaced = main.replace_session_folders(Some(OWNER), &folders);
    replaced.await.unwrap();
    let places = [
        ("s0".into(), Some("f1".into())),
        ("s1".into(), Some(String::new())),
    ];
    main.update_session_placement(&places).await.unwrap();
    let steps = [
        ("live", 0, new_draft("f0")),
        (
            "live",
            1,
            DraftChange::WriteText {
                body: "second".into(),
            },
        ),
        ("trashed", 0, new_draft("f1")),
        ("trashed", 1, DraftChange::Trash),
        ("purged", 0, new_draft("f1")),
        ("purged", 1, DraftChange::Trash),
    ];
    for (n, (id, expected_revision, change)) in steps.into_iter().enumerate() {
        let mutation = DraftMutation {
            operation_id: format!("step-{n}"),
            document_id: id.into(),
            expected_revision,
            change,
        };
        let changed = main.mutate_draft_document(OWNER, &mutation).await.unwrap();
        assert!(matches!(changed, DraftResult::Applied(_)), "{changed:?}");
    }
    let purged = main.draft_document(OWNER, "purged").await.unwrap().unwrap();
    let target = PurgeDraftTarget {
        id: "purged".into(),
        expected_revision: purged.revision,
        expected_trashed_at_ms: purged.trashed_at_ms.unwrap(),
    };
    let purged = main.purge_trashed_drafts(OWNER, &[target]).await.unwrap();
    assert_eq!(purged.unwrap().len(), 1);
    let receipt = json!({
        "receipt_id": "r", "folder_id": "gone", "owner": OWNER, "trashed_at_ms": 9,
        "destination": null, "previous_project": null, "moved_folders": [],
        "moved_sessions": [{"session_id": "s2", "was_implicit": true}], "moved_drafts": [],
    });
    main.execute_for_test(&format!(
        "INSERT INTO folder_trash_only_receipts VALUES('r','{OWNER}','gone',9,'{receipt}',NULL)"
    ))
    .await
    .unwrap();
    main.execute_for_test(&format!(
        "INSERT INTO draft_workspace_folder_imports VALUES('{OWNER}','early','f0')"
    ))
    .await
    .unwrap();
    main
}

async fn import_contract(url: &str, dir: &Path) {
    let main = filled(url, dir).await;
    let before = main.main_library().await.unwrap();
    assert_eq!(
        (before.folders.folders.len(), before.folders.places.len()),
        (3, 2)
    );
    let [documents, versions, operations, tombstones] = before.drafts.counts();
    assert_eq!((documents, tombstones), (2, 1));
    assert!(versions > 0 && operations > 0);

    let home = open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let orphans = main.import_library_for_test(&ledger, &allowed).await;
    assert_eq!(orphans.unwrap(), [""; 0]);
    assert_eq!(ledger.read(library).unwrap(), before);
    assert_eq!(main.main_library().await.unwrap(), before);
    drop(ledger);
    home.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn every_kind_of_row_is_imported() {
    let dir = tempfile::tempdir().unwrap();
    let main = dir.path().join("main.sqlite");
    let url = format!("sqlite://{}?mode=rwc", main.display());
    import_contract(&url, dir.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_every_kind_of_row_is_imported() {
    let dir = tempfile::tempdir().unwrap();
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL").expect("an isolated empty database");
    import_contract(&url, dir.path()).await;
}

/// The tables of a real Store that the import reads.
pub(super) const TABLES: [&str; 9] = [
    "session_folders",
    "draft_document_owners",
    "draft_documents",
    "draft_document_operations",
    "draft_document_history",
    "draft_workspace_folder_imports",
    "draft_document_trash_meta",
    "draft_document_tombstones",
    "draft_document_purged_ops",
];

/// Everything of the sessions except their places.
fn other_columns(dir: &Path) -> String {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    let query = "SELECT name FROM pragma_table_info('sessions') WHERE name<>'folder_id'";
    let mut columns = db.prepare(query).unwrap();
    let columns = columns.query_map([], |row| row.get::<_, String>(0));
    let columns: Vec<_> = columns.unwrap().map(Result::unwrap).collect();
    let columns: Vec<_> = columns
        .iter()
        .map(|name| format!("quote({name})"))
        .collect();
    let query = format!(
        "SELECT {} FROM sessions ORDER BY id",
        columns.join("||','||")
    );
    let mut rows = db.prepare(&query).unwrap();
    let rows = rows.query_map([], |row| row.get::<_, String>(0)).unwrap();
    let rows: Vec<_> = rows.map(Result::unwrap).collect();
    hex_sha256(rows.join("\n").as_bytes())
}

/// The main Store gets exactly these rows, and today's rules work on them.
async fn returns(main: &Store, ledger: &Ledger, there: &Library) {
    let started = Instant::now();
    let returned = main.return_library(ledger).await;
    println!("returned in {:?}", started.elapsed());
    let Ok(returned) = returned else {
        panic!("the way back was refused");
    };
    println!("places without a session {}", returned.without_session);
    assert!(returned.without_session == 0, "a session is missing");
    let back = main.main_library().await.unwrap();
    assert!(back == *there, "the way back differs");
    let left = ledger.read(library).unwrap();
    assert!(left == Library::default(), "the ledger was not cleared");
    assert!(
        main.library_fence().await.unwrap().is_none(),
        "a mark is left"
    );
    let folders = main.load_session_folders().await.unwrap();
    assert!(
        folders.len() == there.folders.folders.len(),
        "a folder is lost"
    );
}

/// Prints counts, digests, sizes and times only. The rows are private, so no
/// assertion may show them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn a_real_library_moves_unchanged() {
    let copy = std::env::var(COPY).expect(COPY);
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let first = store(&dir).await;
    {
        // Of the sessions, only ID, folder and time are real.
        let db = Connection::open(dir.join("main.sqlite")).unwrap();
        db.execute("ATTACH ? AS real", [&copy]).unwrap();
        db.execute_batch(
            "BEGIN;
             INSERT INTO main.machines(id,display_name,connection_mode,platform,architecture)
                 VALUES ('local','Local','outbound_wss','linux','x86_64');
             INSERT INTO main.sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,folder_id,created_at_ms,updated_at_ms)
                 SELECT id,'codex','local','/tmp','t','web','exited',0,folder_id,created_at_ms,created_at_ms FROM real.sessions;",
        )
        .unwrap();
        for table in TABLES.iter().chain(&["folder_trash_only_receipts"]) {
            let query = "SELECT name FROM pragma_table_info(?,'real')";
            let mut columns = db.prepare(query).unwrap();
            let columns = columns.query_map([table], |row| row.get::<_, String>(0));
            let columns: Vec<_> = columns.unwrap().map(Result::unwrap).collect();
            assert!(!columns.is_empty(), "{table} is not in the copy");
            let columns = columns.join(",");
            let query =
                format!("INSERT INTO main.{table}({columns}) SELECT {columns} FROM real.{table}");
            let copied = db.execute(&query, []);
            println!("{table} {}", copied.expect("a row was not copied"));
        }
        db.execute_batch("COMMIT").unwrap();
    }
    let started = Instant::now();
    let main = first.main_library().await.unwrap();
    println!("read in {:?}", started.elapsed());
    let contents = &main.folders;
    let [documents, versions, operations, tombstones] = main.drafts.counts();
    println!(
        "folders {} places {} documents {documents} versions {versions} operations {operations} \
         tombstones {tombstones}",
        contents.folders.len(),
        contents.places.len()
    );
    let digest = main.drafts.digest().unwrap();
    println!("drafts {digest}");
    println!(
        "folders {}",
        hex_sha256(&serde_json::to_vec(contents).unwrap())
    );

    let home = open(&dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let size = || {
        let state = state(&dir);
        let files = ["home.sqlite3", "home.sqlite3-wal"];
        files.map(|file| std::fs::metadata(state.join(file)).map_or(0, |meta| meta.len()))
    };
    let before = size();
    let allowed = floor_of(&dir, ledger_format::LIBRARY);
    let sessions = other_columns(&dir);
    assert!(first.fence_library().await.is_ok(), "no mark");
    let started = Instant::now();
    let orphans = first.import_library_for_test(&ledger, &allowed).await;
    println!("imported in {:?}", started.elapsed());
    let Ok(orphans) = orphans else {
        panic!("the import was refused");
    };
    let orphans = orphans.len();
    println!(
        "folders without a parent {orphans}, ledger {before:?} -> {:?}",
        size()
    );
    let stored = ledger.read(library).unwrap();
    let folders = |library: &Library| library.folders.folders.clone();
    let unlike = |a: &Library, b: &Library| {
        let (a, b) = (folders(a), folders(b));
        a.iter().filter(|row| !b.contains(row)).count()
    };
    println!(
        "different: folders {}, places equal {}, {:?}",
        unlike(&stored, &main),
        stored.folders.places == main.folders.places,
        stored.drafts.differences(&main.drafts)
    );
    assert!(stored.drafts == main.drafts, "a draft differs");
    assert!(unlike(&stored, &main) == orphans, "a folder differs");
    assert!(
        stored.folders.places == main.folders.places,
        "a place differs"
    );
    assert!(
        orphans > 0 || stored == main,
        "a folder, place or receipt differs"
    );
    assert!(
        first.main_library().await.unwrap() == main,
        "the source changed"
    );
    // The rules can work on it.
    let started = Instant::now();
    let tree = stored.folders.clone().tree().unwrap();
    let live = ledger.read(live_heads).unwrap().len();
    println!(
        "{} folders, {live} live drafts in {:?}",
        tree.folders().len(),
        started.elapsed()
    );

    // The way back, first unchanged and then with changes made in the ledger.
    returns(&first, &ledger, &stored).await;
    println!("way back unchanged: equal");
    assert!(first.fence_library().await.is_ok(), "no second mark");
    let again = first.import_library_for_test(&ledger, &allowed).await;
    assert!(again.is_ok(), "the second import was refused");
    let changes = "UPDATE core_library_folders SET name=name||'x',revision=revision+1;
        UPDATE core_library_places SET folder='' WHERE rowid%3=0;
        DELETE FROM core_library_places WHERE rowid%5=0;
        DELETE FROM core_library_document_receipts WHERE rowid%7=0;";
    let write = ledger.core::<LibraryTables, _>(WriteClass::Control, move |tx| {
        Ok(tx.execute_batch(changes)?)
    });
    assert!(write.await.is_ok(), "the ledger was not changed");
    let changed = ledger.read(library).unwrap();
    println!(
        "changed: folders {}, places {} -> {}, drafts equal {}",
        unlike(&changed, &stored),
        stored.folders.places.len(),
        changed.folders.places.len(),
        changed.drafts == stored.drafts
    );
    assert!(changed != stored, "nothing was changed");
    returns(&first, &ledger, &changed).await;
    println!("way back changed: equal");
    assert!(
        other_columns(&dir) == sessions,
        "another column of a session changed"
    );
    println!("other columns of the sessions: equal");
    drop(ledger);
    home.shutdown().await.unwrap();
}
