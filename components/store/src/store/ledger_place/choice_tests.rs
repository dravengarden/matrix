//! What every domain with a choice has to pass: call [`a_choice_always_works`] for it.
use std::path::Path;

use futures::future::BoxFuture;
use serde_json::{Value, json};

use super::{
    settle::{There, in_ledger},
    *,
};
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::preferences::faults::failing_at,
};

/// The host after a person has put back a main Store from before the move.
pub(in crate::store) struct Restored<D: Settle> {
    /// Store some rows in a new main Store. At least one has begun and has no end yet.
    pub main: for<'a> fn(&'a Store) -> BoxFuture<'a, Result<()>>,
    /// What the ledger does after the move: that one ends, under the same ID.
    pub later: fn(&CoreTx<'_, D>) -> Result<()>,
    /// What `read_main` reads besides the rows that move, of another domain.
    pub also_reads: &'static [&'static str],
    /// Without any work that goes on.
    pub with: fn() -> D::With,
}

/// The next process. A domain that is in doubt is not connected.
pub(in crate::store) async fn start<D: Domain>(dir: &Path) -> (Store, Ledger) {
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let located = store.locate_domain::<D>(Some(home.clone()));
    located.await.unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap();
    let ledger = Ledger::start(writer);
    let _ = store.connect_domain::<D>(&ledger).await;
    (store, ledger)
}

pub(in crate::store) async fn move_out<D: Domain>(dir: &Path, store: &Store, ledger: &Ledger) {
    let floor = dir.join("floor");
    let text = json!({"schema": 1, "readerSchema": D::FORMAT}).to_string();
    std::fs::write(&floor, text).unwrap();
    let writes: &'static [u32] = Box::leak(Box::new([D::FORMAT]));
    let home = dir.join("home");
    let moved = store.move_domain::<D>(&home, ledger, &floor, writes);
    moved.await.unwrap();
}

/// A consistent copy, which no process has open.
pub(in crate::store) async fn back_up(store: &Store, to: &Path) {
    let copy = format!("VACUUM INTO '{}'", to.display());
    store.execute_for_test(&copy).await.unwrap();
}

pub(in crate::store) fn put_back(from: &Path, to: &Path) {
    // Another file, so that a connection that is not closed yet cannot touch the copy.
    for more in ["", "-wal", "-shm"] {
        let _ = std::fs::remove_file(format!("{}{more}", to.display()));
    }
    std::fs::copy(from, to).unwrap();
}

fn there<D: Domain>(dir: &Path, ledger: &Ledger) -> Option<There<D::Rows>> {
    let home = dir.join("home");
    let read = |db: &Connection| in_ledger::<D>(&*db.unchecked_transaction()?, &home);
    ledger.read(read).unwrap()
}

pub(in crate::store) async fn settle<D: Settle>(
    store: &Store,
    keep: Keep,
    with: &D::With,
) -> Result<Value> {
    let shown = store.doubt::<D>(with).await?.context("no doubt")?;
    for side in ["main", "home"] {
        assert_eq!(shown[side]["refused"], Value::Null, "{} {side}", D::NAME);
    }
    let accept = shown["accept"].as_str().context("nobody can choose")?;
    store.settle::<D>(keep, accept, with).await?;
    Ok(shown)
}

/// The same IDs have other rows in both stores, and something in the old ones has begun.
/// A person can still go on with either side, also after a crash during the choice, and
/// also without the ledger. Both sides stay readable.
pub(in crate::store) async fn a_choice_always_works<D: Settle>(case: &Restored<D>) {
    let dir = tempfile::tempdir().unwrap();
    let (store, _ledger) = start::<D>(dir.path()).await;
    (case.main)(&store).await.unwrap();
    every_table_has_a_fence::<D>(dir.path(), &store, case.also_reads).await;
    for (keep, point) in [
        (Keep::Main, None),
        (Keep::Main, Some("after the choice is noted")),
        (Keep::Main, Some("before the settled rows")),
        (Keep::Main, Some("after the settled rows")),
        (Keep::Main, Some("after the ledger commit")),
        (Keep::Home, None),
        (Keep::Home, Some("after the choice is noted")),
        (Keep::Home, Some("after the ledger commit")),
    ] {
        let dir = tempfile::tempdir().unwrap();
        choose(dir.path(), case, keep, point).await;
    }
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    restored(dir, case).await;
    std::fs::remove_dir_all(dir.join("home")).unwrap();
    let (store, _ledger) = start::<D>(dir).await;
    store.set_moved_mark::<D>(Some("moved:gone")).await.unwrap();
    let located = store.locate_domain::<D>(Some(dir.join("home")));
    located.await.unwrap();
    assert_eq!(store.place_of::<D>().await, DomainPlace::Lost);
    let shown = settle::<D>(&store, Keep::Main, &(case.with)()).await;
    assert_eq!(shown.unwrap()["home"], Value::Null);
    assert_eq!(store.place_of::<D>().await, DomainPlace::Main);
}

pub(super) async fn restored<D: Settle>(dir: &Path, case: &Restored<D>) {
    let (store, ledger) = start::<D>(dir).await;
    (case.main)(&store).await.unwrap();
    let before = dir.join("before.sqlite");
    back_up(&store, &before).await;
    move_out::<D>(dir, &store, &ledger).await;
    let later = case.later;
    ledger.core(WriteClass::Control, later).await.unwrap();
    drop((store, ledger));
    put_back(&before, &dir.join("main.sqlite"));
}

async fn choose<D: Settle>(
    dir: &Path,
    case: &Restored<D>,
    keep: Keep,
    point: Option<&'static str>,
) {
    let name = format!("{} {keep:?} {point:?}", D::NAME);
    let with = (case.with)();
    restored(dir, case).await;
    let (mut store, mut ledger) = start::<D>(dir).await;
    assert_eq!(store.place_of::<D>().await, DomainPlace::Lost, "{name}");
    let main = D::read_main(&store).await.unwrap();
    let home = there::<D>(dir, &ledger).unwrap().rows;
    assert!(main != home, "{name}: nothing ended in the ledger");
    let joined = match keep {
        Keep::Main => D::join(main.clone(), Some(&home), &with),
        Keep::Home => D::join(home.clone(), Some(&main), &with),
    };
    let joined = joined.unwrap();

    if let Some(point) = point {
        let broken = failing_at(point, settle::<D>(&store, keep, &with)).await;
        assert!(broken.is_err(), "{name}");
        assert!(store.stay::<D>().await.is_err(), "{name}");
        drop((store, ledger));
        (store, ledger) = start::<D>(dir).await;
        assert_eq!(store.place_of::<D>().await, DomainPlace::Lost, "{name}");
        let shown = store.doubt::<D>(&with).await.unwrap().unwrap();
        assert_eq!(shown["last_choice"]["keep"], json!(keep), "{name}");
    }
    // The first file has what was there before anything changed.
    let first = store.last_choice::<D>().await.unwrap();
    settle::<D>(&store, keep, &with).await.unwrap();
    let last = store.last_choice::<D>().await.unwrap();
    let file = first.or(last).unwrap()["both_sides"].clone();
    let file = std::fs::read(file.as_str().unwrap()).unwrap();
    let file: Value = serde_json::from_slice(&file).unwrap();
    assert_eq!(file["main"], D::copy(&main).unwrap(), "{name}");
    assert_eq!(file["home"], D::copy(&home).unwrap(), "{name}");
    drop((store, ledger));

    let (store, ledger) = start::<D>(dir).await;
    assert!(store.doubt::<D>(&with).await.unwrap().is_none(), "{name}");
    let there = there::<D>(dir, &ledger);
    if keep == Keep::Main {
        assert_eq!(store.place_of::<D>().await, DomainPlace::Main, "{name}");
        assert!(D::read_main(&store).await.unwrap() == joined, "{name}");
        assert!(there.is_none(), "{name}");
    } else {
        assert_eq!(store.place_of::<D>().await, DomainPlace::Home, "{name}");
        assert!(there.unwrap().rows == joined, "{name}");
    }
}

/// Without one of its tables a domain cannot read its rows. So each table of the main
/// Store that this shows has to be in `main_tables`, or a change of it during a move is lost.
pub(in crate::store) async fn every_table_has_a_fence<D: Domain>(
    dir: &Path,
    store: &Store,
    also_reads: &[&str],
) {
    D::read_main(store).await.unwrap();
    store.fence::<D>().await.unwrap();
    let reads = async || D::read_main(store).await.is_ok();
    let wrong = unfenced(dir, &D::main_tables(), also_reads, reads).await;
    assert!(wrong.is_empty(), "{}: {wrong:?}", D::NAME);
}

/// The tables of the main Store that `reads` needs and nobody names.
pub(in crate::store) async fn unfenced(
    dir: &Path,
    own: &[String],
    also_reads: &[&str],
    reads: impl AsyncFn() -> bool,
) -> Vec<String> {
    let db = Connection::open(dir.join("main.sqlite")).unwrap();
    db.busy_timeout(Duration::from_secs(5)).unwrap();
    // Nothing that names the table follows it to its other name.
    let quiet = "PRAGMA synchronous=OFF; PRAGMA foreign_keys=OFF; PRAGMA legacy_alter_table=ON";
    db.execute_batch(quiet).unwrap();
    let tables: Vec<String> = {
        let query = "SELECT name FROM pragma_table_list \
             WHERE schema='main' AND type='table' AND name NOT LIKE 'sqlite_%'";
        let mut query = db.prepare(query).unwrap();
        let names = query.query_map([], |row| row.get(0)).unwrap();
        names.collect::<Result<_, _>>().unwrap()
    };
    assert!(own.iter().all(|table| tables.contains(table)), "{own:?}");
    let mut wrong = Vec::new();
    for table in tables {
        let rename = |from: &str, to: &str| {
            let rename = format!("ALTER TABLE \"{from}\" RENAME TO \"{to}\"");
            db.execute_batch(&rename).unwrap();
        };
        rename(&table, "away_for_a_moment");
        let needed = !reads().await;
        rename("away_for_a_moment", &table);
        let known = own.contains(&table) || also_reads.contains(&&*table);
        if needed && !known {
            wrong.push(table);
        }
    }
    wrong
}

/// Every table, index and trigger of both stores.
pub(in crate::store) fn schemas(dir: &Path) -> Vec<(String, Option<String>)> {
    let mut all = Vec::new();
    for file in ["main.sqlite", "home/home.sqlite3"] {
        let db = Connection::open(dir.join(file)).unwrap();
        let query = "SELECT name,sql FROM sqlite_schema ORDER BY name";
        let mut query = db.prepare(query).unwrap();
        let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)));
        all.extend(rows.unwrap().map(Result::unwrap));
    }
    all
}
