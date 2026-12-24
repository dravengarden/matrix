//! The mark in the main Store, and the way back.
use std::os::unix::process::ExitStatusExt as _;

use super::{
    folder_only::new_draft,
    import::{OWNER, filled, library},
    *,
};
use crate::actor_ledger::WriteClass;
use crate::store::{
    draft_documents::{DraftMutation, DraftResult},
    fixtures::session,
    library::{
        fence::{Fence, Returned},
        import::Library,
    },
};

const TABLES: [&str; 10] = [
    "session_folders",
    "draft_document_owners",
    "draft_documents",
    "draft_document_operations",
    "draft_document_history",
    "draft_document_trash_meta",
    "draft_document_tombstones",
    "draft_document_purged_ops",
    "draft_workspace_folder_imports",
    "folder_trash_only_receipts",
];

fn sqlite(dir: &Path) -> String {
    format!("sqlite://{}?mode=rwc", dir.join("main.sqlite").display())
}

fn postgres() -> String {
    std::env::var("MATRIX_TEST_POSTGRES_URL").expect("an isolated empty database")
}

/// The first column of a table: an update of it to itself changes no row.
fn first_column(table: &str) -> &'static str {
    match table {
        "session_folders" => "id",
        "folder_trash_only_receipts" => "receipt_id",
        _ => "owner_user_id",
    }
}

fn is_refused(result: Result<()>, what: &str) {
    let error = result.expect_err(what);
    assert!(
        format!("{error:#}").contains("library_moved"),
        "{what}: {error:#}"
    );
}

async fn create_draft(main: &Store, id: &str) -> Result<()> {
    let mutation = DraftMutation {
        operation_id: format!("create-{id}"),
        document_id: id.into(),
        expected_revision: 0,
        change: new_draft("f0"),
    };
    let changed = main.mutate_draft_document(OWNER, &mutation).await?;
    assert!(matches!(changed, DraftResult::Applied(_)), "{changed:?}");
    Ok(())
}

async fn fence_contract(url: &str, dir: &Path) {
    let main = filled(url, dir).await;
    let place = |folder: Option<&str>| [("s2".to_owned(), folder.map(ToOwned::to_owned))];

    // Without the mark every one of these statements runs.
    assert_eq!(main.library_fence().await.unwrap(), None);
    for table in TABLES {
        let column = first_column(table);
        let same = format!("UPDATE {table} SET {column}={column}");
        main.execute_for_test(&same).await.unwrap();
    }
    main.update_session_placement(&place(Some("f0")))
        .await
        .unwrap();
    main.update_session_placement(&place(None)).await.unwrap();
    create_draft(&main, "before").await.unwrap();

    main.fence_library().await.unwrap();
    main.fence_library().await.unwrap();
    assert_eq!(main.library_fence().await.unwrap(), Some(Fence::Moved));
    let before = main.main_library().await.unwrap();
    for table in TABLES {
        let column = first_column(table);
        for change in [
            format!("INSERT INTO {table} SELECT * FROM {table}"),
            format!("UPDATE {table} SET {column}={column}"),
            format!("DELETE FROM {table}"),
        ] {
            is_refused(main.execute_for_test(&change).await, &change);
        }
    }
    let folder = main.replace_session_folders(Some(OWNER), &[]).await;
    is_refused(folder, "today's change of the folders");
    let placed = main.update_session_placement(&place(Some("f0"))).await;
    is_refused(placed, "today's change of a place");
    is_refused(create_draft(&main, "late").await, "today's new draft");
    let insert = "INSERT INTO sessions(id,provider,machine_id,cwd,title,origin,status,next_seq,folder_id)
        SELECT 'other',provider,machine_id,cwd,title,origin,status,0,'f0' FROM sessions WHERE id='s2'";
    is_refused(
        main.execute_for_test(insert).await,
        "a new session in a folder",
    );

    // Every other write of a session.
    main.execute_for_test("UPDATE sessions SET folder_id=folder_id,title='new'")
        .await
        .unwrap();
    main.insert_session(&session("s3")).await.unwrap();
    for id in ["s0", "s1", "s2"] {
        let ids = [id.to_owned()];
        main.set_sessions_trashed(&ids, Some(7)).await.unwrap();
        main.set_sessions_trashed(&ids, None).await.unwrap();
    }
    assert_eq!(main.main_library().await.unwrap(), before);
    // One session in a folder, one that its user put at the top level.
    for id in ["s0", "s1"] {
        main.set_sessions_trashed(&[id.to_owned()], Some(8))
            .await
            .unwrap();
        main.delete_session(id).await.unwrap();
    }
    main.execute_for_test("DELETE FROM sessions WHERE id='s1'")
        .await
        .unwrap();
    let after = main.main_library().await.unwrap();
    assert_eq!(after.folders.places, []);
    assert_eq!(after.folders.folders, before.folders.folders);
    assert_eq!(after.drafts, before.drafts);

    // An import that did not happen.
    let home = open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    main.unfence_library(&ledger).await.unwrap();
    assert_eq!(main.library_fence().await.unwrap(), None);
    main.update_session_placement(&place(Some("f0")))
        .await
        .unwrap();
    create_draft(&main, "late").await.unwrap();
    drop(ledger);
    home.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn only_the_mark_refuses_changes_and_only_of_the_library() {
    let dir = tempfile::tempdir().unwrap();
    fence_contract(&sqlite(dir.path()), dir.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_only_the_mark_refuses_changes_and_only_of_the_library() {
    let dir = tempfile::tempdir().unwrap();
    fence_contract(&postgres(), dir.path()).await;
}

/// A change that has passed its trigger still counts: the mark waits for it.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_the_mark_waits_for_a_running_change() {
    let dir = tempfile::tempdir().unwrap();
    let main = filled(&postgres(), dir.path()).await;
    let running = tokio::spawn({
        let main = main.clone();
        async move {
            let slow = "WITH first AS (UPDATE session_folders SET name='late' WHERE id='f0')
                SELECT pg_sleep(2)";
            main.execute_for_test(slow).await
        }
    });
    tokio::time::sleep(Duration::from_millis(500)).await;
    let started = Instant::now();
    main.fence_library().await.unwrap();
    assert!(started.elapsed() > Duration::from_millis(500));
    let library = main.main_library().await.unwrap();
    assert!(library.folders.folders.iter().any(|row| row.name == "late"));
    running.await.unwrap().unwrap();
}

/// Switch, and change something of every kind in the ledger. Without its format
/// mark, which this release cannot read yet, so that the Home opens again.
async fn moved(main: &Store, home: &OpenedHomeAdmission, dir: &Path) -> Library {
    let ledger = home.service.ledger().await.unwrap();
    main.fence_library().await.unwrap();
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let orphans = main.import_library_for_test(&ledger, &allowed).await;
    assert_eq!(orphans.unwrap(), [""; 0]);
    let changes = "UPDATE core_library_folders SET name='renamed',revision=revision+1,position=8
            WHERE id='f1';
        INSERT INTO core_library_folders
            SELECT 'f9',owner,'new',parent,project,position,defaults,NULL,1,5,6
            FROM core_library_folders WHERE id='f0';
        UPDATE core_library_places SET folder='f9' WHERE session='s0';
        DELETE FROM core_library_places WHERE session='s1';
        INSERT INTO core_library_places VALUES('s2',''),('gone','f9');
        DELETE FROM core_library_documents WHERE id='live';
        INSERT INTO core_library_document_receipts VALUES('other','o','h','d',4);
        INSERT INTO core_library_folder_imports VALUES('other','d','f9');
        UPDATE core_library_receipts SET undone_at_ms=11;
        DROP TABLE ledger_use;";
    let write = ledger.core::<LibraryTables, _>(WriteClass::Control, move |tx| {
        Ok(tx.execute_batch(changes)?)
    });
    write.await.unwrap();
    ledger.read(library).unwrap()
}

/// What the main Store has after the way back.
fn without_gone(mut library: Library) -> Library {
    library.folders.places.retain(|(id, _)| id != "gone");
    library
}

async fn way_back_contract(url: &str, dir: &Path) {
    let main = filled(url, dir).await;
    let home = open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let nothing = main.return_library(&ledger).await.unwrap_err().to_string();
    assert!(nothing.contains("has not moved"), "{nothing}");
    let there = moved(&main, &home, dir).await;
    let refused = main.unfence_library(&ledger).await.unwrap_err().to_string();
    assert!(refused.contains("is in the Home ledger"), "{refused}");

    // Not while something still moves.
    let open_transfer = "INSERT INTO core_library_transfers VALUES('t','o','p','s','d','k',NULL,1)";
    for (change, open) in [
        (open_transfer, true),
        ("DELETE FROM core_library_transfers", false),
    ] {
        let write = ledger
            .core::<LibraryTables, _>(WriteClass::Control, move |tx| Ok(tx.execute_batch(change)?));
        write.await.unwrap();
        if open {
            let refused = main.return_library(&ledger).await.unwrap_err().to_string();
            assert!(refused.contains("is still open"), "{refused}");
            assert_eq!(main.library_fence().await.unwrap(), Some(Fence::Moved));
        }
    }

    let returned = main.return_library(&ledger).await.unwrap();
    assert_eq!(returned, Returned { without_session: 1 });
    assert_eq!(main.main_library().await.unwrap(), without_gone(there));
    assert_eq!(ledger.read(library).unwrap(), Library::default());
    assert_eq!(main.library_fence().await.unwrap(), None);
    // Today's server goes on with these rows, and a second switch is possible.
    create_draft(&main, "after").await.unwrap();
    let before = main.main_library().await.unwrap();
    main.fence_library().await.unwrap();
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let again = main.import_library_for_test(&ledger, &allowed).await;
    again.unwrap();
    assert_eq!(ledger.read(library).unwrap(), before);
    drop(ledger);
    home.shutdown().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn the_way_back_returns_every_row() {
    let dir = tempfile::tempdir().unwrap();
    way_back_contract(&sqlite(dir.path()), dir.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_the_way_back_returns_every_row() {
    let dir = tempfile::tempdir().unwrap();
    way_back_contract(&postgres(), dir.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let (store, home) = (store(&dir).await, open(&dir).await);
    let ledger = home.service.ledger().await.unwrap();
    store.return_library(&ledger).await.unwrap();
}

/// SIGKILL at every step between the two databases.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_way_back_loses_nothing_and_can_be_repeated() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, mark, cleared) in [
        ("inside the way back", Fence::Moved, false),
        ("after the library is back", Fence::Returned, false),
        ("after the ledger is cleared", Fence::Returned, true),
    ] {
        let root = tempfile::tempdir().unwrap();
        let dir = root.path();
        let main = filled(&sqlite(dir), dir).await;
        let home = open(dir).await;
        let there = moved(&main, &home, dir).await;
        let runtime = Arc::downgrade(&home.runtime().unwrap());
        home.shutdown().await.unwrap();
        drop((main, home));
        gone(&runtime).await;
        let ended = Process::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(KILL_AT, point)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");

        let (main, home) = (store(dir).await, open(dir).await);
        let ledger = home.service.ledger().await.unwrap();
        assert_eq!(main.library_fence().await.unwrap(), Some(mark), "{point}");
        let left = ledger.read(library).unwrap();
        assert_eq!(left == Library::default(), cleared, "{point}");
        main.return_library(&ledger).await.unwrap();
        assert_eq!(main.library_fence().await.unwrap(), None);
        assert_eq!(ledger.read(library).unwrap(), Library::default());
        let expected = without_gone(there);
        assert_eq!(main.main_library().await.unwrap(), expected, "{point}");
        drop(ledger);
        home.shutdown().await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_difference_leaves_the_library_in_the_ledger() {
    let root = tempfile::tempdir().unwrap();
    let dir = root.path();
    let main = filled(&sqlite(dir), dir).await;
    let home = open(dir).await;
    let there = moved(&main, &home, dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let stopped = failing_at("after the library is back", main.return_library(&ledger)).await;
    stopped.unwrap_err();
    main.execute_for_test("UPDATE session_folders SET name='other' WHERE id='f9'")
        .await
        .unwrap();
    let refused = main.return_library(&ledger).await.unwrap_err().to_string();
    assert!(refused.contains("the ledger keeps it"), "{refused}");
    assert_eq!(main.library_fence().await.unwrap(), Some(Fence::Moved));
    assert_eq!(ledger.read(library).unwrap(), there);
    main.return_library(&ledger).await.unwrap();
    assert_eq!(main.main_library().await.unwrap(), without_gone(there));
    drop(ledger);
    home.shutdown().await.unwrap();
}

/// Prints the time of a write with and without the triggers.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "a measurement"]
async fn the_cost_of_the_triggers() {
    const ROWS: usize = 20_000;
    let dir = tempfile::tempdir().unwrap();
    drop(filled(&sqlite(dir.path()), dir.path()).await);
    let db = Connection::open(dir.path().join("main.sqlite")).unwrap();
    let triggers: Vec<(String, String)> = db
        .prepare("SELECT name,sql FROM sqlite_schema WHERE type='trigger' AND name LIKE '%\\_moved' ESCAPE '\\'")
        .unwrap()
        .query_map([], |row| Ok((row.get(0)?, row.get(1)?)))
        .unwrap()
        .collect::<Result<_, _>>()
        .unwrap();
    assert_eq!(triggers.len(), 32);
    let writes = [
        "UPDATE session_folders SET position=position+1 WHERE id='f0'",
        "UPDATE draft_documents SET value=value WHERE id='live'",
        "UPDATE sessions SET folder_id='f'||?1 WHERE id='s2'",
        "UPDATE sessions SET title=?1 WHERE id='s2'",
    ];
    for round in 0..3 {
        for with in [true, false] {
            for (name, sql) in &triggers {
                let change = if with {
                    sql.clone()
                } else {
                    format!("DROP TRIGGER {name}")
                };
                // They are there at first.
                if !(with && round == 0) {
                    db.execute_batch(&change).unwrap();
                }
            }
            for write in writes {
                db.execute_batch("BEGIN").unwrap();
                let started = Instant::now();
                for n in 0..ROWS {
                    // Like sqlx, one prepared statement for all.
                    let mut statement = db.prepare_cached(write).unwrap();
                    let count = statement.parameter_count();
                    let changed = match count {
                        0 => statement.execute([]),
                        _ => statement.execute([n]),
                    };
                    assert_eq!(changed.unwrap(), 1);
                }
                let each = started.elapsed() / u32::try_from(ROWS).unwrap();
                db.execute_batch("ROLLBACK").unwrap();
                println!("round {round} triggers {with} {each:?} {write}");
            }
        }
    }
}
