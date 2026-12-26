//! A ledger that is gone, or another one in its place, does not say how a move
//! ended. Only a ledger that this move had prepared can.
use std::path::Path;

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{
        account_controls::ledger::HoldTables, agents::home::rows::CatalogTables,
        machines::ledger::MachineTables, managed_calls::ledger::CallTables,
        notices::ledger::NoticeTables, notices::watches::WatchTables,
        runtime_incidents::SignalTables, session_pinned_docs::home::PinTables, tasks::TaskTables,
        workflows::ledger::WorkflowTables,
    },
};

/// What the main Store has after a crash.
#[derive(Clone, Copy, Debug)]
enum Ended {
    /// The ledger has the rows, and only the last mark is missing. A way back that
    /// ended before its commit in the ledger leaves the same.
    AfterTheCommit,
    BeforeTheCommit,
}

fn ledger(home: &Path) -> Ledger {
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    Ledger::start(HomeWriter::open(home, 10, 1024, Startup::Live, evidence).unwrap())
}

/// The next process.
async fn start(dir: &Path) -> Store {
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    store
}

async fn found<D: Domain>(dir: &Path) -> (DomainPlace, Option<String>, Option<String>) {
    let store = start(dir).await;
    store
        .locate_domain::<D>(Some(dir.join("home")))
        .await
        .unwrap();
    let refused = store.stay::<D>().await.err();
    let refused = refused.map(|error| format!("{error:#}"));
    let mark = store.moved_mark::<D>().await.unwrap();
    (store.place_of::<D>().await, mark, refused)
}

fn put(from: &Path, to: &Path) {
    for name in ["home.sqlite3-shm", "home.sqlite3-wal", "home.sqlite3"] {
        let _ = std::fs::remove_file(to.join(name));
        if from.join(name).exists() {
            std::fs::rename(from.join(name), to.join(name)).unwrap();
        }
    }
}

async fn case<D: Domain>(ended: Ended) {
    let name = D::NAME;
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (home, away) = (dir.join("home"), dir.join("away"));
    std::fs::create_dir(&home).unwrap();
    std::fs::create_dir(&away).unwrap();
    let floor = dir.join("floor");
    let text = format!(r#"{{"schema":1,"readerSchema":{}}}"#, D::FORMAT);
    std::fs::write(&floor, text).unwrap();

    // A new installation has neither a ledger nor a mark.
    let main = (DomainPlace::Main, None, None);
    assert_eq!(found::<D>(dir).await, main, "{name}");
    let store = start(dir).await;
    store.locate_domain::<D>(Some(home.clone())).await.unwrap();
    let open = ledger(&home);
    if matches!(ended, Ended::AfterTheCommit) {
        let writes: &'static [u32] = Box::leak(Box::new([D::FORMAT]));
        let moved = store.move_domain::<D>(&home, &open, &floor, writes);
        moved.await.unwrap();
    } else {
        open.install_core::<D>().unwrap();
        open.install_core::<Begun>().unwrap();
        let begun = |tx: &CoreTx<'_, Begun>| {
            let row = "INSERT INTO core_begun_moves VALUES(?,'g')";
            Ok(tx.execute(row, [D::NAME])?)
        };
        open.core(WriteClass::Control, begun).await.unwrap();
    }
    // Of the same move, but its end is not noted.
    let mark = store.moved_mark::<D>().await.unwrap();
    let begun = if D::REPEATS {
        move_mark(MOVING, "g")
    } else {
        MOVING.to_owned()
    };
    let mark = mark.map_or(begun, |mark| mark.replace(MOVED, MOVING));
    store.set_moved_mark::<D>(Some(&mark)).await.unwrap();
    // Those that move together have the same mark.
    for name in D::TOGETHER {
        store.set_mark(name, Some(&mark)).await.unwrap();
    }
    drop((store, open));
    let unfinished = mark;

    let file = home.join("home.sqlite3");
    put(&home, &away);
    let lost = |(place, mark, refused): (DomainPlace, Option<String>, Option<String>)| {
        assert_eq!(place, DomainPlace::Lost, "{name} {ended:?}");
        assert_eq!(mark.as_deref(), Some(&*unfinished), "{name} {ended:?}");
        // The person reads what is wrong, and never gets the old rows.
        assert_eq!(refused.unwrap(), format!("{name} lost: {NO_WITNESS}"));
    };
    lost(found::<D>(dir).await);
    // Also not by a second start, and not when an empty ledger was created there.
    lost(found::<D>(dir).await);
    drop(ledger(&home));
    assert!(file.exists());
    lost(found::<D>(dir).await);

    std::fs::write(&file, b"damaged".repeat(1000)).unwrap();
    let (place, mark, refused) = found::<D>(dir).await;
    assert_eq!(place, DomainPlace::Unreadable, "{name} {ended:?}");
    assert_eq!(mark.as_deref(), Some(&*unfinished), "{name} {ended:?}");
    assert!(refused.unwrap().contains(name));

    // Its own ledger still knows how the move ended.
    put(&away, &home);
    let known = match ended {
        Ended::AfterTheCommit => (
            DomainPlace::Home,
            Some(unfinished.replace(MOVING, MOVED)),
            None,
        ),
        Ended::BeforeTheCommit => main,
    };
    assert_eq!(found::<D>(dir).await, known, "{name} {ended:?}");
}

async fn both<D: Domain>() {
    case::<D>(Ended::AfterTheCommit).await;
    case::<D>(Ended::BeforeTheCommit).await;
}

#[tokio::test]
async fn an_open_move_of_a_live_domain_without_its_ledger_is_lost() {
    both::<ReceiptTables>().await;
    both::<ExperimentTables>().await;
    both::<SignalTables>().await;
    both::<PinTables>().await;
}

#[tokio::test]
async fn an_open_move_of_a_later_domain_without_its_ledger_is_lost() {
    both::<CatalogTables>().await;
    both::<CallTables>().await;
    both::<TaskTables>().await;
    both::<WorkflowTables>().await;
    both::<WatchTables>().await;
    both::<NoticeTables>().await;
}

#[tokio::test]
async fn an_open_move_of_a_dark_domain_without_its_ledger_is_lost() {
    both::<HoldTables>().await;
    both::<crate::store::provider_accounts::home::Tables>().await;
    both::<MachineTables>().await;
}
