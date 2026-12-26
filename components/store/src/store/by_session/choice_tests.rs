//! What every part with a choice for each session has to pass: call
//! [`a_session_can_always_be_chosen`] for it.
use std::path::Path;

use futures::future::BoxFuture;
use rusqlite::Connection;
use serde_json::{Value, json};

use super::*;
use crate::{
    actor_ledger::{HomeWriter, RecoveryEvidence, Startup},
    store::{
        fixtures::session as example,
        ledger_place::{Keep, choice_tests::unfenced},
        preferences::faults::failing_at,
        session_lineage::purge_list,
    },
};

/// The rows of one session, before and after its move.
pub(in crate::store) struct Case<D: SessionDomain> {
    /// Store some rows of a new session, at least one in each table. One of them has begun
    /// or is uncertain, and has no end yet.
    pub main: for<'a> fn(&'a Store, &'a str) -> BoxFuture<'a, Result<()>>,
    /// It ends, so that the session can move.
    pub ends: for<'a> fn(&'a Store, &'a str) -> BoxFuture<'a, Result<()>>,
    /// What the ledger does after the move: something else begins.
    pub later: fn(&CoreTx<'_, D>, &str) -> Result<()>,
    /// What `read_main` reads besides the rows that move, of another part.
    pub also_reads: &'static [&'static str],
    /// Without any work that goes on.
    pub with: fn() -> D::With,
}

/// The next process.
pub(in crate::store) async fn start(dir: &Path) -> (Store, Ledger) {
    let url = format!("sqlite://{}/main.sqlite?mode=rwc", dir.display());
    let store = Store::connect(&url, dir.join("artifacts")).await.unwrap();
    store.migrate().await.unwrap();
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let evidence = RecoveryEvidence {
        deleted: &[],
        revoked: &[],
    };
    let writer = HomeWriter::open(&home, 10, 1 << 20, Startup::Live, evidence).unwrap();
    let ledger = Ledger::start(writer);
    store.connect_by_session(&ledger, &home);
    (store, ledger)
}

pub(in crate::store) async fn fill<D: SessionDomain>(case: &Case<D>, store: &Store, session: &str) {
    store.insert_session(&example(session)).await.unwrap();
    (case.main)(store, session).await.unwrap();
}

pub(in crate::store) async fn move_there<D: SessionDomain>(
    store: &Store,
    dir: &Path,
    session: &str,
    to_home: bool,
) -> Result<()> {
    let floor = dir.join("floor");
    let text = json!({"schema": 1, "readerSchema": D::FORMAT}).to_string();
    std::fs::write(&floor, text).unwrap();
    let writes: &'static [u32] = Box::leak(Box::new([D::FORMAT]));
    store
        .move_one_session::<D>(session, to_home, &floor, writes)
        .await
}

/// The rows of the side that answers.
pub(in crate::store) async fn kept<D: SessionDomain>(store: &Store, session: &str) -> D::Rows {
    let stay = store.sessions_stay().await;
    let here = stay.side_of::<D>(session).await.unwrap();
    let (ledger, pool) = store.by_session::<D>().unwrap();
    if let Some(here) = here {
        here.rows(D::read).await.unwrap()
    } else {
        let there = |db: &Connection| there(db, D::NAME, session);
        assert_eq!(ledger.read(there).unwrap(), None);
        let mut db = sql::acquire(pool).await.unwrap();
        D::read_main(&mut db, session).await.unwrap()
    }
}

async fn closed<D: SessionDomain>(store: &Store, session: &str) -> bool {
    let stay = store.sessions_stay().await;
    stay.side_of::<D>(session).await.is_err()
}

const OWN: &str = "own";
/// Each mark that a move, a restore or another release can leave.
const MARKED: [&str; 9] = [
    "",
    "moving:own",
    "home:own",
    "returning:own",
    "home:other",
    "moving:other",
    "returning:other",
    "doubt",
    "later:own",
];
const KILLS: [&str; 3] = [
    "before the choice is noted",
    "after the choice is noted",
    "after the ledger commit",
];

/// What the ledger has.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Row {
    None,
    Step(&'static str),
    /// `home`, and the file was put back from a copy since.
    Older,
}

const ROWS: [Row; 5] = [
    Row::None,
    Row::Step("begun"),
    Row::Step("home"),
    Row::Step("main"),
    Row::Older,
];

/// Any mark of the main Store with any state of the ledger: both agree, or a person can go
/// on with either side, also after a crash during the choice. No other session is touched
/// or waits, and both sides stay readable.
pub(in crate::store) async fn a_session_can_always_be_chosen<D: SessionDomain>(case: &Case<D>) {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    for witness in ["here", "there"] {
        fill(case, &store, witness).await;
        (case.ends)(&store, witness).await.unwrap();
    }
    every_table_has_a_fence::<D>(dir, &store, case.also_reads).await;
    move_there::<D>(&store, dir, "there", true).await.unwrap();
    changes_are_refused::<D>(&store, "there").await;

    let mut made = Vec::new();
    for mark in MARKED {
        for row in ROWS {
            for keep in [Keep::Main, Keep::Home] {
                let kills = KILLS.map(Some);
                for kill in kills.into_iter().chain([None]) {
                    // A crash does not depend on why a person chooses.
                    if kill.is_some() && !matches!((mark, row), ("", Row::Step("home"))) {
                        continue;
                    }
                    let session = format!("s{}", made.len());
                    let name = format!("{} {mark} {row:?} {keep:?} {kill:?}", D::NAME);
                    make(case, &store, &ledger, &session, (mark, row)).await;
                    made.push((session, name, mark, row, keep, kill));
                }
            }
        }
    }
    let before = [
        kept::<D>(&store, "here").await,
        kept::<D>(&store, "there").await,
    ];
    let doubts = store.recover_sessions::<D>().await.unwrap();
    for (session, name, mark, row, keep, kill) in made {
        let agrees = match (mark, row) {
            ("", Row::None | Row::Step("begun" | "main"))
            | ("moving:own", Row::Step("begun"))
            | ("returning:own", Row::Step("main")) => Some(Side::Main),
            ("moving:own" | "home:own" | "returning:own", Row::Step("home")) => Some(Side::Home),
            _ => None,
        };
        let doubt = doubts.iter().any(|(id, _)| *id == session);
        assert_eq!(doubt, agrees.is_none(), "{name}");
        if let Some(side) = agrees {
            let stay = store.sessions_stay().await;
            let here = stay.side_of::<D>(&session).await.unwrap();
            assert_eq!(here.is_some(), side == Side::Home, "{name}");
            continue;
        }
        choose::<D>(&store, &session, &name, keep, kill, &(case.with)()).await;
    }
    assert!(store.recover_sessions::<D>().await.unwrap().is_empty());
    let after = [
        kept::<D>(&store, "here").await,
        kept::<D>(&store, "there").await,
    ];
    assert!(before == after, "{}: another session has changed", D::NAME);
}

/// The host as it is after the restore of a file.
async fn make<D: SessionDomain>(
    case: &Case<D>,
    store: &Store,
    ledger: &Ledger,
    session: &str,
    (mark, row): (&'static str, Row),
) {
    fill(case, store, session).await;
    let (_, pool) = store.by_session::<D>().unwrap();
    let mut db = sql::acquire(pool).await.unwrap();
    let rows = D::read_main(&mut db, session).await.unwrap();
    drop(db);
    let (later, of) = (case.later, session.to_owned());
    let write = move |tx: &CoreTx<'_, D>| {
        let step = match row {
            Row::None => return Ok(()),
            Row::Step(step) => step,
            Row::Older => HOME,
        };
        put(tx, &of, step, OWN)?;
        if step == HOME {
            D::write(tx, &of, &rows)?;
            later(tx, &of)?;
        }
        if row == Row::Older {
            let older = "UPDATE core_by_session_places SET restored=-1 WHERE session_id=?";
            tx.execute(older, [&of])?;
        }
        Ok(())
    };
    ledger.core(WriteClass::Control, write).await.unwrap();
    if !mark.is_empty() {
        store.change_mark::<D>(session, Some(mark)).await.unwrap();
    }
}

async fn choose<D: SessionDomain>(
    store: &Store,
    session: &str,
    name: &str,
    keep: Keep,
    kill: Option<&'static str>,
    with: &D::With,
) {
    assert!(closed::<D>(store, session).await, "{name}");
    let both = store.both_rows::<D>(session).await.unwrap();
    let shown = store.session_doubt::<D>(session, with).await.unwrap();
    let shown = shown.unwrap();
    // Only what the ledger has can be chosen there.
    assert_eq!(shown["home"].is_object(), both.home.is_some(), "{name}");
    let keep = if both.home.is_some() {
        keep
    } else {
        Keep::Main
    };
    for side in ["main", "home"] {
        assert_eq!(shown[side]["refused"], Value::Null, "{name}: {side}");
    }
    let accept = shown["accept"].as_str().unwrap();
    let wrong = store
        .choose_session::<D>(session, keep, "other", with)
        .await;
    assert!(wrong.is_err(), "{name}");
    let joined = both.joined::<D>(keep, with).unwrap();
    let mut accept = accept.to_owned();
    let settle = |accept: String| async move {
        store
            .choose_session::<D>(session, keep, &accept, with)
            .await
    };
    if let Some(kill) = kill {
        assert!(failing_at(kill, settle(accept)).await.is_err(), "{name}");
        // The next start changes nothing about it, and the person chooses again.
        store.recover_sessions::<D>().await.unwrap();
        assert!(closed::<D>(store, session).await, "{name}");
        let shown = store.session_doubt::<D>(session, with).await.unwrap();
        let shown = shown.unwrap();
        if kill != KILLS[0] {
            assert_eq!(shown["last_choice"]["keep"], json!(keep), "{name}");
        }
        accept = shown["accept"].as_str().unwrap().to_owned();
    }
    // The rows of the ledger are gone after a kill at the end of a choice for main.
    settle(accept).await.unwrap();
    assert!(kept::<D>(store, session).await == joined, "{name}");
    store.recover_sessions::<D>().await.unwrap();
    let none = store.session_doubt::<D>(session, with).await.unwrap();
    assert!(none.is_none(), "{name}");
    if kill.is_none()
        && let Some(home) = &both.home
    {
        let (_, pool) = store.by_session::<D>().unwrap();
        let mut db = sql::acquire(pool).await.unwrap();
        let record = read_mark(&mut db, &choice::<D>(session)).await.unwrap();
        let record: Value = serde_json::from_str(&record.unwrap()).unwrap();
        let file = std::fs::read(record["both_sides"].as_str().unwrap()).unwrap();
        let file: Value = serde_json::from_slice(&file).unwrap();
        assert_eq!(file["main"], D::copy(&both.main).unwrap(), "{name}");
        assert_eq!(file["home"], D::copy(home).unwrap(), "{name}");
    }
}

async fn every_table_has_a_fence<D: SessionDomain>(dir: &Path, store: &Store, also: &[&str]) {
    let own: Vec<_> = D::MAIN
        .iter()
        .map(|(table, _)| (*table).to_owned())
        .collect();
    let reads = async || {
        let (_, pool) = store.by_session::<D>().unwrap();
        let mut db = sql::acquire(pool).await.unwrap();
        D::read_main(&mut db, "here").await.is_ok()
    };
    let wrong = unfenced(dir, &own, also, reads).await;
    assert!(wrong.is_empty(), "{}: {wrong:?}", D::NAME);
}

/// The SQL of `MAIN` finds the rows of the session, so nothing changes one any more.
async fn changes_are_refused<D: SessionDomain>(store: &Store, session: &str) {
    for (table, of) in D::MAIN {
        let column = format!("SELECT name FROM pragma_table_info('{table}') LIMIT 1");
        let (_, pool) = store.by_session::<D>().unwrap();
        let column: String = sql::query_scalar(&column).fetch_one(pool).await.unwrap();
        let own = of.replace("{}", table);
        let change = format!("UPDATE {table} SET {column}={column} WHERE ({own})='{session}'");
        let refused = store.execute_for_test(&change).await;
        let refused = refused.expect_err(&format!("{table} has no row of the session"));
        assert!(refused.to_string().contains("have moved"), "{refused}");
    }
}

/// Whether `text` uses the ledger beside [`Here`], and is about the part with the tables
/// `core_<name>_*` and the type `part`.
fn goes_past_here(text: &str, name: &str, part: &str) -> bool {
    let code: String = text
        .lines()
        .filter(|line| !line.trim_start().starts_with("//"))
        .flat_map(|line| [line, "\n"])
        .collect();
    let about = [
        format!("core_{name}_"),
        format!("<{part}>"),
        format!(", {part}>"),
    ];
    about.iter().any(|about| code.contains(about))
        && (code.replace(".read()", "").contains(".read(")
            || [
                ".core(",
                ".core::<",
                ".of::<",
                "unchecked_transaction(",
                "Connection::open",
            ]
            .iter()
            .any(|direct| code.contains(direct)))
}

/// The rows of a session that has moved have one way in, and it cannot be forgotten.
#[test]
fn every_part_reaches_its_rows_through_the_handle() {
    let rows = "let rows = \"SELECT id FROM core_notes_deliveries\";";
    for (text, past) in [
        ("here.rows(all).await", false),
        ("here.change(end).await", false),
        ("let notes = here.within(tx)?;", false),
        ("// ledger.read(all)", false),
        ("let turn = turn.read().await;", false),
        ("ledger.read(all)", true),
        ("ledger\n    .read(\n|db| all(db))", true),
        ("ledger.core(class, end).await", true),
        ("ledger.core::<NoteTables, _>(class, end)", true),
        ("end(&tx.of::<NoteTables>())", true),
        ("Connection::open_with_flags(path, flags)", true),
    ] {
        let of = |text: &str| goes_past_here(text, "notes", "NoteTables");
        assert_eq!(of(&format!("{rows}\n{text}")), past, "{text}");
        let named = format!("fn end(tx: &CoreTx<'_, NoteTables>) {{}}\n{text}");
        assert_eq!(of(&named), past, "{text}");
        assert!(!of(&format!(
            "SELECT id FROM core_other_rows\n{}",
            "ledger.read(all)"
        )));
    }

    let mut found = Vec::new();
    let mut directories = vec![Path::new(env!("CARGO_MANIFEST_DIR")).join("src")];
    while let Some(directory) = directories.pop() {
        for entry in std::fs::read_dir(directory).unwrap() {
            let path = entry.unwrap().path();
            let name = path.file_name().unwrap().to_string_lossy();
            let mut words = name.split(['_', '.']);
            if words.any(|word| ["test", "tests"].contains(&word)) {
                continue;
            }
            if path.is_dir() {
                directories.push(path);
            } else if name.ends_with(".rs") {
                let text = std::fs::read_to_string(&path).unwrap();
                let parts = purge_list::one_by_one_parts();
                if parts
                    .iter()
                    .any(|(name, part)| goes_past_here(&text, name, part))
                {
                    found.push(path);
                }
            }
        }
    }
    assert!(found.is_empty(), "use `Here` instead: {found:?}");
}
