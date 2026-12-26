//! What may go wrong between the two stores while the catalog moves, in a forced order
//! and in both directions.
use std::sync::{Arc, Mutex};

use super::*;
use crate::store::preferences::faults::meanwhile_at;

const WAYS: [DomainPlace; 2] = [DomainPlace::Home, DomainPlace::Main];
const TABLES: [&str; 10] = [
    "agent_policy_profiles",
    "agent_skills",
    "agent_mcp_servers",
    "routes",
    "agent_replacements",
    "agent_revisions",
    "agents",
    "policy_profiles",
    "skills",
    "mcp_servers",
];

async fn go(dir: &Path, store: &Store, home: &OpenedHomeAdmission, to: DomainPlace) -> Result<()> {
    let ledger = home.service.ledger().await.unwrap();
    if to == DomainPlace::Home {
        let floor = floor(dir, FORMAT);
        Box::pin(store.move_catalog_for_test(&state(dir), &ledger, &floor)).await
    } else {
        Box::pin(store.return_catalog(&ledger)).await
    }
}

/// A catalog on the other side of `to`.
async fn before(dir: &Path, to: DomainPlace) -> (Store, OpenedHomeAdmission) {
    let store = store(dir).await;
    sequence::seed(&store).await.unwrap();
    store.migrate().await.unwrap();
    // The only table that the seed leaves empty.
    let replaced = "INSERT INTO agent_replacements VALUES(?,'op','digest','{}')";
    main(dir).execute(replaced, [OWNER]).unwrap();
    let home = started(dir, &store).await;
    if to == DomainPlace::Main {
        move_to_home(dir, &store, &home).await;
    }
    (store, home)
}

fn main(dir: &Path) -> Connection {
    Connection::open(dir.join("main.sqlite")).unwrap()
}

/// How many rows each table loses. `None` if the deletion is refused.
fn delete_all(dir: &Path) -> Vec<Option<usize>> {
    let db = main(dir);
    db.execute_batch("PRAGMA foreign_keys=OFF").unwrap();
    let delete = |table| db.execute(&format!("DELETE FROM {table}"), []).ok();
    TABLES.map(delete).into()
}

/// The ledger of an earlier move, or a main Store from before the last one, never goes
/// on by itself, also if both have the same rows. A person can choose either.
#[tokio::test(flavor = "multi_thread")]
async fn a_copy_from_before_another_move_asks_a_person() {
    for changed in [false, true] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, home) = before(dir, DomainPlace::Main).await;
        backup(dir, "first");
        go(dir, &store, &home, DomainPlace::Main).await.unwrap();
        if changed {
            create(&store, "new").await;
        }
        backup(dir, "back");
        go(dir, &store, &home, DomainPlace::Home).await.unwrap();
        backup(dir, "second");
        drop((store, home));
        for (from, ledger) in [("back", "first"), ("second", "first"), ("back", "second")] {
            for keep in [Keep::Main, Keep::Home] {
                let case = format!("{changed} {from} {ledger} {keep:?}");
                restore(dir, Some(from), Some(ledger));
                let rows = [
                    super::super::store(dir).await.main_catalog().await.unwrap(),
                    ledger_rows(dir),
                ];
                assert_eq!(rows[0] != rows[1], changed && ledger == "first", "{case}");
                // Also not by a second start.
                asks(dir).await;
                let (store, home) = start(dir).await;
                let accept = is_refused(&store).await["accept"].clone();
                go(dir, &store, &home, DomainPlace::Main).await.unwrap_err();
                settle(&store, &home, keep, &accept).await.unwrap();
                drop((store, home));
                let (store, _home) = start(dir).await;
                assert!(store.catalog_difference().await.unwrap().is_none());
                let (place, kept) = match keep {
                    Keep::Main => (DomainPlace::Main, &rows[0]),
                    Keep::Home => (DomainPlace::Home, &rows[1]),
                };
                assert_eq!(store.catalog_domain_place().await, place, "{case}");
                assert!(store.main_catalog().await.unwrap() == *kept, "{case}");
            }
        }
        for both in ["first", "back", "second"] {
            restore(dir, Some(both), Some(both));
            let (store, _home) = start(dir).await;
            assert!(store.catalog_difference().await.unwrap().is_none());
            store.agents(OWNER).await.unwrap();
        }
    }
}

/// While both stores have the rows, nothing takes one out of the main Store.
#[tokio::test(flavor = "multi_thread")]
async fn no_row_of_the_catalog_is_deleted_during_a_move() {
    for to in WAYS {
        for point in [
            "after the mark",
            "before the ledger commit",
            "after the ledger commit",
        ] {
            if to == DomainPlace::Main && point == "after the mark" {
                continue;
            }
            let dir = tempfile::tempdir().unwrap();
            let dir = dir.path();
            let (store, home) = before(dir, to).await;
            let rows = store.main_catalog().await.unwrap();
            let seen = Arc::new(Mutex::new(None));
            let (at, own) = (Arc::clone(&seen), dir.to_owned());
            let delete = move || *at.lock().unwrap() = Some(delete_all(&own));
            let moved = meanwhile_at(point, delete, go(dir, &store, &home, to)).await;
            moved.unwrap();
            let seen = seen.lock().unwrap().take().expect("the point was reached");
            assert_eq!(seen, [None; 10], "{to:?} {point}");
            assert_eq!(store.catalog_domain_place().await, to);
            assert!(store.main_catalog().await.unwrap() == rows);
            // Afterwards a deletion works as before.
            let deleted = delete_all(dir);
            let all = deleted.iter().all(|rows| rows.is_some_and(|rows| rows > 0));
            assert!(all, "{deleted:?}");
        }
    }
}

/// Just before the fence closes, a row is still deleted. The way back is refused, and
/// the ledger gives the row back.
#[tokio::test(flavor = "multi_thread")]
async fn a_row_deleted_before_the_fence_stops_the_way_back() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, home) = before(dir, DomainPlace::Main).await;
    let rows = ledger_rows(dir);
    let own = dir.to_owned();
    let delete = move || {
        let gone = main(&own).execute("DELETE FROM routes", []).unwrap();
        assert!(gone > 0);
    };
    let back = go(dir, &store, &home, DomainPlace::Main);
    let refused = meanwhile_at("after the main commit", delete, back).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("other Agents"), "{refused}");
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Home);
    assert!(ledger_rows(dir) == rows);
    store.agent_route(OWNER, "coder").await.unwrap();
    sequence::policies(&store, &OWNERS).await.unwrap();
    assert!(store.main_catalog().await.unwrap() == rows);
    go(dir, &store, &home, DomainPlace::Main).await.unwrap();
    assert!(store.main_catalog().await.unwrap() == rows);
}

/// The rows that a person chose are not the ones that would go on.
#[tokio::test(flavor = "multi_thread")]
async fn a_choice_does_not_cover_a_row_that_is_deleted_afterwards() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    two_backups(dir, false).await;
    restore(dir, None, Some("early"));
    let ledger = ledger_rows(dir);
    let (store, home) = start(dir).await;
    let accept = is_refused(&store).await["accept"].clone();
    let own = dir.to_owned();
    let delete = move || {
        main(&own).execute("DELETE FROM routes", []).unwrap();
    };
    let choose = settle(&store, &home, Keep::Main, &accept);
    let refused = meanwhile_at("after the main commit", delete, choose).await;
    let refused = refused.unwrap_err().to_string();
    assert!(refused.contains("other Agents"), "{refused}");
    assert!(ledger_rows(dir) == ledger);
    let accept = is_refused(&store).await["accept"].clone();
    settle(&store, &home, Keep::Main, &accept).await.unwrap();
    assert_eq!(store.catalog_domain_place().await, DomainPlace::Main);
}

/// The ledger has decided, and the main Store cannot note it. Then nobody gets an
/// answer, no choice is taken, and the next start knows where the catalog is.
#[tokio::test(flavor = "multi_thread")]
async fn an_end_that_is_not_noted_closes_the_catalog() {
    for (to, change) in WAYS.into_iter().zip(["UPDATE", "DELETE"]) {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, home) = before(dir, to).await;
        let rows = store.main_catalog().await.unwrap();
        let broken = format!(
            "CREATE TRIGGER broken BEFORE {change} ON agent_api_operations
             WHEN OLD.owner_user_id='matrix.moved' AND OLD.operation_id='catalog'
                 AND OLD.request_hash LIKE 'moving%'
             BEGIN SELECT RAISE(ABORT,'the disk is full'); END"
        );
        main(dir).execute_batch(&broken).unwrap();
        let error = format!("{:#}", go(dir, &store, &home, to).await.unwrap_err());
        assert!(error.contains("the disk is full"), "{error}");
        assert_eq!(store.catalog_domain_place().await, DomainPlace::Lost);
        store.agents(OWNER).await.unwrap_err();
        let accept = store.catalog_difference().await.unwrap().unwrap()["accept"].clone();
        settle(&store, &home, Keep::Main, &accept)
            .await
            .unwrap_err();
        assert_eq!(store.catalog_domain_place().await, DomainPlace::Lost);
        main(dir).execute_batch("DROP TRIGGER broken").unwrap();
        drop((store, home));

        let (store, home) = start(dir).await;
        assert_eq!(store.catalog_domain_place().await, to);
        assert!(store.catalog_difference().await.unwrap().is_none());
        assert!(store.main_catalog().await.unwrap() == rows, "{to:?}");
        create(&store, "later").await;
        for to in WAYS {
            go(dir, &store, &home, to).await.unwrap();
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
#[ignore = "the child process of the test below"]
async fn way_back_child() {
    let dir = PathBuf::from(std::env::var_os(DIR).expect(DIR));
    let (store, home) = start(&dir).await;
    if store.catalog_domain_place().await == DomainPlace::Home {
        go(&dir, &store, &home, DomainPlace::Main).await.unwrap();
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_killed_way_back_leaves_all_rows_or_none() {
    let (_, module) = module_path!().split_once("::").unwrap();
    for (point, left) in [
        ("after the main commit", false),
        ("between the first marks", false),
        ("before the ledger commit", false),
        ("after the ledger commit", true),
        ("before the end is noted", true),
        ("between the last marks", true),
        ("after the end is noted", true),
    ] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        drop(before(dir, DomainPlace::Main).await);
        let rows = ledger_rows(dir);
        for kill_at in [point, "never"] {
            let status = std::process::Command::new(std::env::current_exe().unwrap())
                .args([&format!("{module}::way_back_child"), "--exact", "--ignored"])
                .env(DIR, dir)
                .env(KILL_AT, kill_at)
                .stdout(Stdio::null())
                .status()
                .unwrap();
            let killed = kill_at != "never";
            assert_eq!(status.signal(), killed.then_some(9), "{point}: {status}");
            assert_eq!(status.success(), !killed, "{point}: {status}");
            let gone = left || !killed;
            assert_eq!(ledger_rows(dir) == Domain::default(), gone, "{point}");
        }
        let (store, _home) = start(dir).await;
        assert_eq!(store.catalog_domain_place().await, DomainPlace::Main);
        assert!(store.main_catalog().await.unwrap() == rows, "{point}");
        store.agents(OWNER).await.unwrap();
    }
}
