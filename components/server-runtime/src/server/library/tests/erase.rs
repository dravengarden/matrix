//! Erasing the old rows of drafts that were deleted for ever.
use std::{collections::BTreeMap, os::unix::process::ExitStatusExt as _};

use super::{
    fence::{is_refused, postgres, sqlite},
    folder_only::new_draft,
    import::{OWNER, filled, library},
    *,
};
use crate::actor_ledger::WriteClass;
use crate::store::{
    draft_documents::{DraftChange, DraftMutation, DraftResult, PurgeDraftTarget},
    library::{erase::OldCopies, fence::Fence},
};

/// Has a draft with the same ID as one that is deleted.
const OTHER: &str = "bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb";
const DOOMED: &str = "words of a draft that is deleted for ever";
const POINTS: [&str; 3] = [
    "after the fence opened",
    "after the old copies are deleted",
    "after the fence closed",
];

async fn change(main: &Store, owner: &str, id: &str, revision: i64, change: DraftChange) {
    let mutation = DraftMutation {
        operation_id: format!("{id}-{revision}"),
        document_id: id.into(),
        expected_revision: revision,
        change,
    };
    let changed = main.mutate_draft_document(owner, &mutation).await.unwrap();
    assert!(matches!(changed, DraftResult::Applied(_)), "{changed:?}");
}

async fn located(main: &Store, home: &OpenedHomeAdmission, dir: &Path) {
    main.locate_library(Some(state(dir)), None).await.unwrap();
    let ledger = home.service.ledger().await.unwrap();
    let commands = commands(&home.service);
    main.connect_library(&ledger, commands).await.unwrap();
    assert!(main.library_home().await.unwrap().is_some());
}

/// The library has moved. Then one draft with old rows was deleted for ever,
/// and one went back into its session.
async fn deleted_after_the_move(url: &str, dir: &Path) -> (Store, OpenedHomeAdmission) {
    let main = filled(url, dir).await;
    for (owner, id) in [(OWNER, "doomed"), (OTHER, "doomed"), (OWNER, "back")] {
        let mut new = new_draft("f0");
        if let DraftChange::Create {
            parent_id, body, ..
        } = &mut new
        {
            *parent_id = None;
            *body = if (owner, id) == (OWNER, "doomed") {
                DOOMED.into()
            } else {
                format!("{owner} {id}")
            };
        }
        change(&main, owner, id, 0, new).await;
        let body = format!("{owner} {id} once more");
        change(&main, owner, id, 1, DraftChange::WriteText { body }).await;
        change(&main, owner, id, 2, DraftChange::Trash).await;
    }
    // Versions are kept only some time apart.
    let second = r#"INSERT INTO draft_document_history(owner_user_id,document_id,revision,value)
        SELECT owner_user_id,document_id,2,replace(value,'"revision":1,','"revision":2,')
        FROM draft_document_history WHERE document_id='doomed' AND revision=1"#;
    main.execute_for_test(second).await.unwrap();
    let refused = main.old_copies_of_deleted_drafts().await.unwrap_err();
    assert!(refused.to_string().contains("no old copies"), "{refused}");
    let refused = main.erase_old_copies_of_deleted_drafts(0).await;
    assert!(refused.is_err());

    let home = open(dir).await;
    let ledger = home.service.ledger().await.unwrap();
    main.fence_library().await.unwrap();
    let allowed = floor_of(dir, ledger_format::LIBRARY);
    let orphans = main.import_library_for_test(&ledger, &allowed).await;
    assert_eq!(orphans.unwrap(), [""; 0]);
    located(&main, &home, dir).await;
    let nothing = main.old_copies_of_deleted_drafts().await.unwrap();
    assert_eq!(nothing, OldCopies::default());

    let draft = main.draft_document(OWNER, "doomed").await.unwrap().unwrap();
    let target = PurgeDraftTarget {
        id: "doomed".into(),
        expected_revision: draft.revision,
        expected_trashed_at_ms: draft.trashed_at_ms.unwrap(),
    };
    let purged = main.purge_trashed_drafts(OWNER, &[target]).await.unwrap();
    assert_eq!(purged.unwrap().len(), 1);
    // `trashed` has the note of a deletion and is still there: it must stay.
    let changes = format!(
        "DELETE FROM core_library_document_history WHERE document='back';
         DELETE FROM core_library_documents WHERE id='back';
         INSERT INTO core_library_document_tombstones
             VALUES('{OWNER}','back',4,1,'op','row','s0',3,1),
                   ('{OWNER}','trashed',1,1,NULL,NULL,NULL,NULL,NULL);"
    );
    let write = ledger.core::<LibraryTables, _>(WriteClass::Control, move |tx| {
        Ok(tx.execute_batch(&changes)?)
    });
    write.await.unwrap();
    (main, home)
}

async fn closed(main: Store, home: OpenedHomeAdmission) {
    let runtime = Arc::downgrade(&home.runtime().unwrap());
    home.shutdown().await.unwrap();
    drop((main, home));
    gone(&runtime).await;
}

fn expected() -> OldCopies {
    OldCopies {
        drafts: 1,
        documents: 1,
        versions: 2,
        trash_rows: 1,
        restored: 1,
    }
}

/// Every row of every table.
fn everything(path: &Path) -> BTreeMap<String, Vec<Vec<String>>> {
    let names = "SELECT name FROM sqlite_master WHERE type='table'";
    let table = |name: String| {
        let columns = format!("SELECT name FROM pragma_table_info('{name}')");
        let columns = rows(path, &columns).concat();
        let columns: Vec<_> = columns.iter().map(|c| format!("quote(\"{c}\")")).collect();
        let query = format!("SELECT {} FROM \"{name}\"", columns.join(","));
        let mut all = rows(path, &query);
        all.sort();
        (name, all)
    };
    let names = rows(path, names).concat();
    names.into_iter().map(table).collect()
}

/// Without the rows that may go.
fn without_doomed(
    mut all: BTreeMap<String, Vec<Vec<String>>>,
) -> BTreeMap<String, Vec<Vec<String>>> {
    let doomed = [OWNER, "doomed"].map(|text| format!("'{text}'"));
    for (table, gone) in [
        ("draft_documents", 1),
        ("draft_document_history", 2),
        ("draft_document_trash_meta", 1),
    ] {
        let rows = all.get_mut(table).unwrap();
        let before = rows.len();
        rows.retain(|row| !row.starts_with(&doomed));
        assert_eq!(before - rows.len(), gone, "{table}");
        assert!(!rows.is_empty(), "{table}");
    }
    all
}

/// The fence is closed for all others, the mark is as before, and the way back
/// still gives the main Store every row of the ledger.
async fn closed_and_returns(main: &Store, home: &OpenedHomeAdmission) {
    assert_eq!(main.library_fence().await.unwrap(), Some(Fence::Moved));
    for table in ["draft_documents", "draft_document_history"] {
        let delete = format!("DELETE FROM {table}");
        is_refused(main.execute_for_test(&delete).await, &delete);
    }
    let ledger = home.service.ledger().await.unwrap();
    // The ledger never has a draft and its deletion at once. The main Store
    // would repair that on its first read, and differ.
    let impossible = "DELETE FROM core_library_document_tombstones WHERE document='trashed'";
    let write = ledger.core::<LibraryTables, _>(WriteClass::Control, move |tx| {
        Ok(tx.execute(impossible, [])?)
    });
    assert_eq!(write.await.unwrap(), 1);
    let there = ledger.read(library).unwrap();
    main.return_library(&ledger).await.unwrap();
    assert_eq!(main.library_fence().await.unwrap(), None);
    assert_eq!(main.main_library().await.unwrap(), there);
}

async fn contract(url: &str, dir: &Path) {
    let (main, home) = deleted_after_the_move(url, dir).await;
    let ledger = home.service.ledger().await.unwrap();
    let there = ledger.read(library).unwrap();
    let before = main.main_library().await.unwrap();
    for _ in 0..2 {
        let found = main.old_copies_of_deleted_drafts().await.unwrap();
        assert_eq!(found, expected());
    }
    for other in [0, 2] {
        let refused = main.erase_old_copies_of_deleted_drafts(other).await;
        let refused = refused.unwrap_err().to_string();
        assert!(refused.contains("nothing was erased"), "{refused}");
    }
    for point in POINTS {
        let failed = failing_at(point, main.erase_old_copies_of_deleted_drafts(1)).await;
        assert!(failed.is_err(), "{point}");
        assert_eq!(main.library_fence().await.unwrap(), Some(Fence::Moved));
    }
    assert_eq!(main.main_library().await.unwrap(), before);

    let erased = main.erase_old_copies_of_deleted_drafts(1).await.unwrap();
    assert_eq!(erased, expected());
    assert_ne!(main.main_library().await.unwrap(), before);
    let left = OldCopies {
        restored: 1,
        ..Default::default()
    };
    let found = main.old_copies_of_deleted_drafts().await.unwrap();
    assert_eq!(found, left);
    let again = main.erase_old_copies_of_deleted_drafts(0).await.unwrap();
    assert_eq!(again, left);
    assert_eq!(ledger.read(library).unwrap(), there);
    closed_and_returns(&main, &home).await;
    drop(ledger);
    closed(main, home).await;
}

#[tokio::test(flavor = "multi_thread")]
async fn only_old_copies_of_deleted_drafts_are_erased() {
    let dir = tempfile::tempdir().unwrap();
    contract(&sqlite(dir.path()), dir.path()).await;
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "run nix develop -c just test-postgres (owns an isolated database)"]
async fn postgres_only_old_copies_of_deleted_drafts_are_erased() {
    let dir = tempfile::tempdir().unwrap();
    contract(&postgres(), dir.path()).await;
}

/// Whether the file has the words anywhere, also outside of its rows.
fn has_words(path: &Path) -> bool {
    let db = Connection::open(path).unwrap();
    let checkpoint = "PRAGMA wal_checkpoint(TRUNCATE)";
    let busy: i64 = db.query_row(checkpoint, [], |row| row.get(0)).unwrap();
    assert_eq!(busy, 0);
    drop(db);
    let file = std::fs::read(path).unwrap();
    file.windows(DOOMED.len())
        .any(|words| words == DOOMED.as_bytes())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_file_loses_the_text_and_no_other_row() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let path = dir.join("main.sqlite");
    let (main, home) = deleted_after_the_move(&sqlite(dir), dir).await;
    closed(main, home).await;
    // What earlier changes of the draft left in free space is not its rows.
    Connection::open(&path)
        .unwrap()
        .execute_batch("VACUUM")
        .unwrap();
    assert!(has_words(&path));

    let (main, home) = (store(dir).await, open(dir).await);
    located(&main, &home, dir).await;
    let before = everything(&path);
    main.old_copies_of_deleted_drafts().await.unwrap();
    assert_eq!(everything(&path), before);
    main.erase_old_copies_of_deleted_drafts(1).await.unwrap();
    assert_eq!(everything(&path), without_doomed(before));
    closed(main, home).await;
    assert!(!has_words(&path));
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let (store, home) = (store(&dir).await, open(&dir).await);
    located(&store, &home, &dir).await;
    store.erase_old_copies_of_deleted_drafts(1).await.unwrap();
}

/// SIGKILL at every step.
#[tokio::test(flavor = "multi_thread")]
async fn a_killed_erasing_leaves_the_fence_closed_and_all_or_nothing() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, erased) in POINTS
        .map(|point| (point, false))
        .into_iter()
        .chain([("after the erasing", true)])
    {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let path = dir.join("main.sqlite");
        let (main, home) = deleted_after_the_move(&sqlite(dir), dir).await;
        closed(main, home).await;
        let before = everything(&path);
        let ended = Process::new(std::env::current_exe().unwrap())
            .args([&format!("{module}::child"), "--exact", "--ignored"])
            .env(DIR, dir)
            .env(KILL_AT, point)
            .output()
            .unwrap();
        let said = String::from_utf8_lossy(&ended.stdout);
        assert_eq!(ended.status.signal(), Some(9), "{point}: {said}");

        let (main, home) = (store(dir).await, open(dir).await);
        located(&main, &home, dir).await;
        if erased {
            assert_eq!(everything(&path), without_doomed(before), "{point}");
        } else {
            assert_eq!(everything(&path), before, "{point}");
            let found = main.old_copies_of_deleted_drafts().await.unwrap();
            assert_eq!(found, expected(), "{point}");
            main.erase_old_copies_of_deleted_drafts(1).await.unwrap();
        }
        let found = main.old_copies_of_deleted_drafts().await.unwrap();
        assert_eq!(found.drafts, 0, "{point}");
        closed_and_returns(&main, &home).await;
        closed(main, home).await;
    }
}

/// Without the ledger nobody knows what was deleted.
#[tokio::test(flavor = "multi_thread")]
async fn a_lost_library_erases_nothing() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (main, home) = deleted_after_the_move(&sqlite(dir), dir).await;
    closed(main, home).await;
    let ledger = state(dir).join("home.sqlite3");
    std::fs::rename(&ledger, ledger.with_extension("away")).unwrap();
    let main = store(dir).await;
    main.locate_library(Some(state(dir)), None).await.unwrap();
    assert!(main.library_lost().await.is_some());
    let path = dir.join("main.sqlite");
    let before = everything(&path);
    assert!(main.old_copies_of_deleted_drafts().await.is_err());
    assert!(main.erase_old_copies_of_deleted_drafts(1).await.is_err());
    assert_eq!(everything(&path), before);
}
