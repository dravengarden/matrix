//! A release that runs the actors of sessions starts on a host where no session has
//! moved. It must start as the release before it did.
use std::collections::{BTreeMap, BTreeSet};
use std::time::Instant;

use super::*;

/// About as many as the largest host has.
const COPIES: usize = 664;
const EVENTS: i64 = 20_000;
const SETTINGS: usize = 17_500;
const DISPATCHES: usize = 7_400;
/// One whose prompt waits in a pause, and one that sleeps.
const WAITS: &str = "made-waits";
const SLEEPS: &str = "made-sleeps";

/// Every row of a database, by its table and row ID, with its columns.
type Rows = BTreeMap<(String, i64), BTreeMap<String, String>>;

fn rows(file: &Path) -> Rows {
    let db = Connection::open(file).unwrap();
    let mut rows = Rows::new();
    for table in tables(&db) {
        let names = columns(&db, &table);
        let values: Vec<_> = names
            .iter()
            .map(|name| format!("quote(\"{name}\")"))
            .collect();
        let values = values.join(",");
        // Some have no row ID. Their order is that of their key.
        let query = db
            .prepare(&format!("SELECT {values}, rowid FROM \"{table}\""))
            .or_else(|_| {
                let order = format!("row_number() OVER (ORDER BY {})", names.join(","));
                db.prepare(&format!("SELECT {values}, {order} FROM \"{table}\""))
            });
        let mut query = query.unwrap();
        let mut found = query.query([]).unwrap();
        while let Some(row) = found.next().unwrap() {
            let id = row.get(names.len()).unwrap();
            let named = names.iter().enumerate();
            let columns = named.map(|(at, name)| (name.clone(), row.get(at).unwrap()));
            rows.insert((table.clone(), id), columns.collect());
        }
    }
    rows
}

fn columns(db: &Connection, table: &str) -> Vec<String> {
    let names = format!("SELECT name FROM pragma_table_info('{table}')");
    let mut names = db.prepare(&names).unwrap();
    let names = names.query_map([], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

fn tables(db: &Connection) -> Vec<String> {
    let names = "SELECT name FROM sqlite_schema WHERE type='table'
         AND name NOT LIKE 'sqlite_%' AND sql NOT LIKE 'CREATE VIRTUAL%'";
    let mut names = db.prepare(names).unwrap();
    let names = names.query_map([], |row| row.get(0)).unwrap();
    names.collect::<Result<_, _>>().unwrap()
}

/// What of the two is different, without the IDs of rows and sessions.
fn changes(before: &Rows, after: &Rows) -> BTreeSet<String> {
    let mut changes = BTreeSet::new();
    let what = |key: &(String, i64), row: &BTreeMap<String, String>| {
        let setting = (key.0 == "settings").then(|| row["key"].clone());
        let setting = setting.map(|key| match key.split_once("made-") {
            Some((prefix, _)) => format!("{prefix}*"),
            None => key,
        });
        format!("{} {}", key.0, setting.unwrap_or_default())
    };
    for (key, row) in after {
        match before.get(key) {
            None => {
                changes.insert(format!("new {}", what(key, row)));
            }
            Some(old) => {
                let columns = row.iter().filter(|(name, value)| old[*name] != **value);
                changes.extend(columns.map(|(name, _)| format!("{name} of {}", what(key, row))));
            }
        }
    }
    let gone = before.iter().filter(|(key, _)| !after.contains_key(*key));
    changes.extend(gone.map(|(key, row)| format!("gone {}", what(key, row))));
    changes
}

/// Copies of both sessions, with their settings, and a long transcript.
fn copy_sessions(dir: &Path) {
    let main = dir.join("matrix.sqlite");
    crate::store::fixtures::fill_transcript(&main, SLEEPS, EVENTS, 200);
    let mut db = Connection::open(&main).unwrap();
    let tx = db.transaction().unwrap();
    let copied = |table: &str, own: &str| {
        let names = columns(&tx, table);
        let value = |name: &String| if name == own { "?2" } else { name }.to_owned();
        let values: Vec<_> = names.iter().map(value).collect();
        (names.join(","), values.join(","))
    };
    let sessions = copied("sessions", "id");
    let agents = copied("session_agents", "session_id");
    for from in [WAITS, SLEEPS] {
        for n in 0..COPIES {
            let to = format!("{from}-{n}");
            let (names, values) = &sessions;
            let copy =
                format!("INSERT INTO sessions({names}) SELECT {values} FROM sessions WHERE id=?1");
            assert_eq!(tx.execute(&copy, [from, &to]).unwrap(), 1);
            let (names, values) = &agents;
            let copy = format!(
                "INSERT INTO session_agents({names}) SELECT {values} FROM session_agents
                 WHERE session_id=?1"
            );
            tx.execute(&copy, [from, &to]).unwrap();
            let copy = "INSERT INTO settings(key,value) SELECT replace(key,?1,?2),value
                 FROM settings WHERE key LIKE '%:'||?1";
            tx.execute(copy, [from, &to]).unwrap();
        }
    }
    let number = "WITH RECURSIVE n(i) AS (SELECT 1 UNION ALL SELECT i+1 FROM n WHERE i<?1)";
    let there: usize = tx
        .query_row("SELECT count(*) FROM settings", [], |row| row.get(0))
        .unwrap();
    let more =
        format!("{number} INSERT INTO settings(key,value) SELECT 'filler:'||i,'{{}}' FROM n");
    tx.execute(&more, [SETTINGS - there]).unwrap();
    let more = format!(
        "{number} INSERT INTO prompt_dispatches(session_id,cmid,origin,trigger_origin,
             dispatched_at_ms)
         SELECT '{SLEEPS}-'||(i%{COPIES}),'sent-'||i,'\"human\"','\"human\"',i FROM n"
    );
    tx.execute(&more, [DISPATCHES]).unwrap();
    tx.commit().unwrap();
}

#[test]
fn without_a_moved_session_the_actors_change_send_and_cost_nothing() {
    let directory = tempfile::tempdir().unwrap();
    let (dir, machine) = (directory.path(), Machine::default());
    process(async {
        let controller = HubController::start(dir, &machine).await;
        controller.add_session_of("codex", WAITS).await;
        controller.add_session_of("claude-code", SLEEPS).await;
        controller.hub().set_paused(WAITS, true);
        controller.submit(WAITS, "waits", "waits").await;
        assert!(
            controller
                .hub()
                .store_barrier()
                .unwrap()
                .await
                .unwrap()
                .unwrap()
        );
        controller.end(End::Release).await;
    });
    copy_sessions(dir);
    let (main, ledger) = (dir.join("matrix.sqlite"), state(dir).join("home.sqlite3"));
    // What this start of the release before does with the copies says nothing.
    let life = |actors: bool| {
        let took = process(async {
            let begins = Instant::now();
            let controller = serve_as(dir, &machine, true, actors).await;
            let took = begins.elapsed();
            assert!(!controller.hub().is_actor_session(WAITS));
            assert!(machine.settled().await.is_empty(), "something was sent");
            assert_eq!(machine.launches(), 0);
            controller.end(End::Release).await;
            took
        });
        gone(dir);
        took
    };
    life(false);
    let mut before = [rows(&main), rows(&ledger)];
    let first = before[1].clone();
    let mut done = [BTreeSet::new(), BTreeSet::new()];
    let mut times = [Vec::new(), Vec::new()];
    for round in 0..6 {
        let actors = round % 2 == 1;
        times[usize::from(actors)].push(life(actors).as_millis());
        let after = [rows(&main), rows(&ledger)];
        for (at, name) in ["main", "ledger"].into_iter().enumerate() {
            let changed = changes(&before[at], &after[at]);
            let changed = changed
                .into_iter()
                .map(|change| format!("{name}: {change}"));
            done[usize::from(actors)].extend(changed);
        }
        before = after;
    }
    let sessions = before[0].keys().filter(|(table, _)| table == "sessions");
    assert_eq!(sessions.count(), 2 * COPIES + 2);
    eprintln!(
        "start without actors {:?} ms, with them {:?} ms",
        times[0], times[1]
    );
    eprintln!("every start changes {:?}", done[0]);
    let more: Vec<_> = done[1].difference(&done[0]).collect();
    // The first of them makes the tables of the session actors.
    assert_eq!(more, ["ledger: new core_domains "]);
    let db = Connection::open(&ledger).unwrap();
    let own = tables(&db)
        .into_iter()
        .filter(|table| table.starts_with("core_session"));
    let own: Vec<_> = own.collect();
    assert!(own.contains(&"core_session_owners".to_owned()), "{own:?}");
    let rows = before[1].keys().filter(|(table, _)| own.contains(table));
    assert_eq!(rows.count(), 0);
    let without: Vec<_> = first
        .iter()
        .filter(|row| row.0.0 == "core_domains")
        .collect();
    let made = before[1].iter().filter(|row| row.0.0 == "core_domains");
    let made: Vec<_> = made.filter(|row| !without.contains(row)).collect();
    assert_eq!(made.len(), 1, "{made:?}");
    assert_eq!(made[0].1["name"], "'session'");
}
