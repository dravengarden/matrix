//! The move with a real process that ends, and with real rows.
use std::{
    os::unix::process::ExitStatusExt as _,
    process::{Command, Stdio},
    time::Instant,
};

use super::*;
use crate::{
    digest::hex_sha256,
    ledger_format::{self, LedgerState},
    store::preferences::faults::KILL_AT,
};

/// The directory a child process works in.
const DIR: &str = "MATRIX_TEST_PREFERENCES_DIR";
/// A `SQLite` file with only the preference tables of a real Store.
const COPY: &str = "MATRIX_TEST_PREFERENCES_COPY";

async fn start(dir: &Path) -> (Store, OpenedHomeAdmission) {
    let store = store(dir).await;
    locate(&store, dir).await;
    let home = open(dir).await;
    connect(&store, &home).await;
    (store, home)
}

/// Start a Controller's Store and Home in `dir`, and move.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let store = store(&dir).await;
    if old_rows(&dir)[0].is_empty() {
        sequence::seed(&store, true).await.unwrap();
    }
    locate(&store, &dir).await;
    let home = open(&dir).await;
    move_to(&store, &home, &dir).await.unwrap();
}

fn run_child(dir: &Path, kill_at: &str) -> std::process::ExitStatus {
    let (_, module) = module_path!().split_once("::").unwrap();
    Command::new(std::env::current_exe().unwrap())
        .args([&format!("{module}::child"), "--exact", "--ignored"])
        .env(DIR, dir)
        .env(KILL_AT, kill_at)
        .stdout(Stdio::null())
        .status()
        .unwrap()
}

fn ledger_has_moved(dir: &Path) -> bool {
    let path = state(dir).join("home.sqlite3");
    !rows(
        &path,
        "SELECT digest FROM core_preferences_moved WHERE singleton=1",
    )
    .is_empty()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_move_leaves_the_preferences_in_exactly_one_place() {
    for (point, left_mark, moved) in [
        ("after the mark", "1", false),
        ("before the ledger commit", "1", false),
        ("inside the ledger commit", "1", false),
        ("after the ledger commit", "1", true),
        ("never", "2", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let first = store(dir).await;
        sequence::seed(&first, true).await.unwrap();
        let before = sequence::contents(&first).await.unwrap();
        let rows_before = old_rows(dir);
        let nothing: [Vec<Vec<String>>; 2] = Default::default();
        drop(first);

        // An unmoved domain can be interrupted any number of times.
        for _ in 0..2 {
            let status = run_child(dir, point);
            let killed = (point != "never").then_some(9);
            assert_eq!(status.signal(), killed, "{point}: {status}");
            assert_eq!(status.success(), killed.is_none(), "{point}: {status}");
            assert_eq!(mark(dir), [[left_mark]], "{point}");
            assert_eq!(ledger_has_moved(dir), moved, "{point}");
            let used = ledger_format::inspect(&state(dir));
            if moved {
                assert_eq!(used, LedgerState::InUse(ledger_format::PREFERENCES));
                break;
            }
            assert_eq!(used, LedgerState::Unused);
            assert_eq!(ledger_rows(dir), nothing, "{point}");
        }

        // The next start, with a release that does not move by itself.
        let (next, home) = start(dir).await;
        assert_eq!(sequence::contents(&next).await.unwrap(), before, "{point}");
        assert_eq!(mark(dir).is_empty(), !moved, "{point}");
        assert_eq!(ledger_has_moved(dir), moved, "{point}");
        assert_eq!(old_rows(dir), rows_before, "{point}");

        // A change goes to that place only.
        let edit = change("about", 0, json!({"usage_order":["a"]}));
        let applied = next
            .update_preferences(OWNER_ID, "edit", &edit)
            .await
            .unwrap();
        assert!(matches!(applied, PreferenceResult::Applied(_)));
        assert_eq!(old_rows(dir) == rows_before, moved, "{point}");
        assert_eq!(ledger_rows(dir) == nothing, !moved, "{point}");

        // The move is completed, or was complete.
        let edited = sequence::contents(&next).await.unwrap();
        move_to(&next, &home, dir).await.unwrap();
        assert_eq!(mark(dir), [["2"]], "{point}");
        assert_eq!(sequence::contents(&next).await.unwrap(), edited, "{point}");
        drop((next, home));
        let (last, _home) = start(dir).await;
        assert_eq!(sequence::contents(&last).await.unwrap(), edited, "{point}");
        assert!(ledger_has_moved(dir));
    }
}

/// What the Store answers for every owner, scope and operation in `rows`.
async fn answers(store: &Store, rows: &[Vec<Vec<String>>; 2]) -> Vec<String> {
    let mut lines = Vec::new();
    for row in &rows[0] {
        let read = store.preferences(&row[0], &row[1]).await.unwrap();
        lines.push(format!("{read:?}"));
        let projects = store.superagent_projects(&row[0]).await;
        lines.push(format!("{:?}", projects.map_err(|error| error.to_string())));
    }
    for row in &rows[1] {
        let receipt = store.preference_receipt(&row[0], &row[1]).await.unwrap();
        lines.push(format!("{receipt:?}"));
    }
    let mut owners = store.superagent_owners().await.unwrap();
    owners.sort();
    lines.push(format!("{owners:?}"));
    let documents = store.preference_documents(None).await.unwrap();
    lines.push(format!("{documents:?}"));
    lines
}

/// Prints counts, digests and times only. The rows are private, so no
/// assertion may show them.
#[tokio::test(flavor = "multi_thread")]
#[ignore = "needs a private copy of real rows"]
async fn real_rows_move_unchanged() {
    let copy = std::env::var(COPY).expect(COPY);
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let first = store(&dir).await;
    let source = [
        rows(
            Path::new(&copy),
            "SELECT * FROM user_preferences ORDER BY 1,2",
        ),
        rows(
            Path::new(&copy),
            "SELECT * FROM user_preference_operations ORDER BY 1,2",
        ),
    ];
    {
        let db = Connection::open(dir.join("main.sqlite")).unwrap();
        db.execute("ATTACH ? AS real", [&copy]).unwrap();
        db.execute_batch(
            "BEGIN;
             INSERT INTO main.user_preferences SELECT * FROM real.user_preferences;
             INSERT INTO main.user_preference_operations SELECT * FROM real.user_preference_operations;
             INSERT OR REPLACE INTO main.user_preference_owners SELECT * FROM real.user_preference_owners;
             COMMIT;",
        )
        .unwrap();
    }
    let digest = |rows: &[Vec<Vec<String>>; 2]| hex_sha256(&serde_json::to_vec(rows).unwrap());
    let moved = || {
        rows(
            &state(&dir).join("home.sqlite3"),
            "SELECT CAST(documents AS TEXT),CAST(operations AS TEXT),digest,CAST(at_ms AS TEXT)
             FROM core_preferences_moved",
        )
    };
    locate(&first, &dir).await;
    let before = answers(&first, &source).await;
    assert!(source == old_rows(&dir), "the copy differs");
    println!(
        "documents {} receipts {} rows {} answers {}",
        source[0].len(),
        source[1].len(),
        digest(&source),
        hex_sha256(before.join("\n").as_bytes())
    );

    let home = open(&dir).await;
    let started = Instant::now();
    move_to(&first, &home, &dir).await.unwrap();
    println!("moved in {:?}", started.elapsed());
    let record = moved();
    let check = |step: &str, answers: &[String]| {
        assert!(ledger_rows(&dir) == source, "{step}: the ledger differs");
        assert!(old_rows(&dir) == source, "{step}: the old rows differ");
        assert!(answers == before, "{step}: the answers differ");
        assert!(moved() == record, "{step}: the record of the move differs");
        assert_eq!(mark(&dir), [["2"]]);
        println!(
            "{step}: ledger rows {} answers {}",
            digest(&ledger_rows(&dir)),
            hex_sha256(answers.join("\n").as_bytes())
        );
    };
    check("after the move", &answers(&first, &source).await);
    move_to(&first, &home, &dir).await.unwrap();
    check("after a second move", &answers(&first, &source).await);
    drop((first, home));

    let started = Instant::now();
    let next = store(&dir).await;
    locate(&next, &dir).await;
    println!("located in {:?} after a restart", started.elapsed());
    check(
        "after a restart, before the Home",
        &answers(&next, &source).await,
    );
    let home = open(&dir).await;
    connect(&next, &home).await;
    check("after a restart", &answers(&next, &source).await);
    drop((next, home));

    // Without its mark, as after a crash, the import is not run again.
    let next = store(&dir).await;
    next.execute_for_test(
        "DELETE FROM user_preference_owners WHERE owner_user_id='matrix.preferences'",
    )
    .await
    .unwrap();
    locate(&next, &dir).await;
    let home = open(&dir).await;
    connect(&next, &home).await;
    move_to(&next, &home, &dir).await.unwrap();
    check("after a lost mark", &answers(&next, &source).await);
}
