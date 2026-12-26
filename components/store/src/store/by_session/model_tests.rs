//! A small part of which each session moves by itself, as an example. The marked parts are
//! what an author writes.
use std::{
    os::unix::fs::PermissionsExt as _,
    path::{Path, PathBuf},
};

use rusqlite::{Connection, params};
use serde_json::{Value, json};

use super::{
    choice_tests::{Case, a_session_can_always_be_chosen, fill, kept, move_there, start},
    *,
};
use crate::{
    file_origin::SNAPSHOT_ID,
    session_rows::SessionTables,
    store::{
        ledger_place::{
            Keep,
            choice_tests::{back_up, put_back, schemas},
        },
        preferences::faults::{failing_at, meanwhile_at},
        session_lineage::purge_list,
    },
};

// ---- What an author writes ----

pub(in crate::store) struct NoteTables;

impl CoreTables for NoteTables {
    const NAME: &'static str = "notes";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_notes_deliveries(
            id TEXT PRIMARY KEY,
            session_id TEXT NOT NULL,
            state TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_notes_marks(session_id TEXT PRIMARY KEY, seen TEXT NOT NULL) STRICT;
    "];
}

/// It is sent only from here on, and only by the process that wrote this.
const PREPARING: &str = "preparing";
/// Perhaps it was sent. Held until a person decides, and never sent again by itself.
const UNKNOWN: &str = "unknown";
const DONE: &str = "done";

#[derive(Clone, Debug, PartialEq, serde::Serialize)]
pub(in crate::store) struct Notes {
    /// ID and state.
    deliveries: Vec<(String, String)>,
    /// From `settings`, where most rows belong to no session.
    seen: Option<String>,
}

impl SessionDomain for NoteTables {
    // It has no format of its own, because no host ever moves it.
    const FORMAT: u32 = ledger_format::CATALOG_MOVE;
    const COMMAND: &'static str = "matrix operator home-domains";
    const AFTER: &'static str = "A delivery that either side has begun and not ended is \
         uncertain afterwards.";
    const MAIN: &'static [(&'static str, &'static str)] = &[
        ("note_deliveries", "{}.session_id"),
        (
            "settings",
            "CASE WHEN {}.key LIKE 'notes:%' THEN substr({}.key,7) END",
        ),
    ];
    type Rows = Notes;
    /// Whether one is being sent now.
    type With = bool;

    async fn read_main(db: &mut sqlx::SqliteConnection, session: &str) -> Result<Notes> {
        let rows = "SELECT id,state FROM note_deliveries WHERE session_id=$1 ORDER BY id";
        let rows = sql::query_as(rows).bind(session).fetch_all(&mut *db);
        let seen = "SELECT value FROM settings WHERE key='notes:'||$1";
        Ok(Notes {
            deliveries: rows.await?,
            seen: sql::query_scalar(seen)
                .bind(session)
                .fetch_optional(db)
                .await?,
        })
    }

    async fn write_main(
        db: &mut sqlx::SqliteConnection,
        session: &str,
        rows: &Notes,
    ) -> Result<()> {
        for old in [
            "DELETE FROM note_deliveries WHERE session_id=$1",
            "DELETE FROM settings WHERE key='notes:'||$1",
        ] {
            sql::query(old).bind(session).execute(&mut *db).await?;
        }
        for (id, state) in &rows.deliveries {
            let row = sql::query("INSERT INTO note_deliveries VALUES($1,$2,$3)");
            row.bind(id)
                .bind(session)
                .bind(state)
                .execute(&mut *db)
                .await?;
        }
        if let Some(seen) = &rows.seen {
            let row = sql::query("INSERT INTO settings(key,value) VALUES('notes:'||$1,$2)");
            row.bind(session).bind(seen).execute(db).await?;
        }
        Ok(())
    }

    fn read(db: &Connection, session: &str) -> Result<Notes> {
        let rows = "SELECT id,state FROM core_notes_deliveries WHERE session_id=? ORDER BY id";
        let mut rows = db.prepare(rows)?;
        let rows = rows.query_map([session], |row| Ok((row.get(0)?, row.get(1)?)))?;
        let seen = "SELECT seen FROM core_notes_marks WHERE session_id=?";
        Ok(Notes {
            deliveries: rows.collect::<Result<_, _>>()?,
            seen: db.query_row(seen, [session], |row| row.get(0)).optional()?,
        })
    }

    fn write(tx: &CoreTx<'_, Self>, session: &str, rows: &Notes) -> Result<()> {
        for (id, state) in &rows.deliveries {
            let row = "INSERT INTO core_notes_deliveries VALUES(?,?,?)";
            tx.execute(row, params![id, session, state])?;
        }
        if let Some(seen) = &rows.seen {
            let row = "INSERT INTO core_notes_marks VALUES(?,?)";
            tx.execute(row, [session, seen])?;
        }
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        for rows in ["core_notes_deliveries", "core_notes_marks"] {
            tx.execute(&format!("DELETE FROM {rows} WHERE session_id=?"), [session])?;
        }
        Ok(())
    }

    fn is_over(rows: &Notes) -> Result<()> {
        let open = rows.deliveries.iter().any(|(_, state)| state != DONE);
        ensure!(!open, "a delivery is open");
        Ok(())
    }

    fn join(mut kept: Notes, other: Option<&Notes>, sending: &bool) -> Result<Notes> {
        ensure!(
            !sending,
            "one is being sent; choose again once that has ended"
        );
        for (_, state) in &mut kept.deliveries {
            if state == PREPARING {
                UNKNOWN.clone_into(state);
            }
        }
        // One that only the other side knows was perhaps sent, or a person still has to
        // decide about it.
        for (id, state) in other.map_or(&[][..], |other| &other.deliveries) {
            if !kept.deliveries.iter().any(|(own, _)| own == id) && state != DONE {
                kept.deliveries.push((id.clone(), UNKNOWN.to_owned()));
            }
        }
        kept.deliveries.sort();
        Ok(kept)
    }

    fn facts(rows: &Notes) -> Value {
        json!(rows)
    }

    fn loses(joined: &Notes, sides: &[&Notes]) -> Value {
        let rows = sides.iter().flat_map(|side| &side.deliveries);
        let gone = rows.filter(|row| !joined.deliveries.contains(row));
        let seen = sides.iter().map(|side| &side.seen);
        let seen = seen.filter(|seen| seen.is_some() && **seen != joined.seen);
        json!({"deliveries": gone.collect::<Vec<_>>(), "seen": seen.collect::<Vec<_>>()})
    }
}

/// What the shared test needs.
pub(in crate::store) const CASE: Case<NoteTables> = Case {
    main: |store, session| {
        Box::pin(async move {
            let table = "CREATE TABLE IF NOT EXISTS note_deliveries(id TEXT PRIMARY KEY, \
                 session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE, \
                 state TEXT NOT NULL)";
            store.execute_for_test(table).await?;
            for row in [
                format!("INSERT INTO note_deliveries VALUES('{session}-x','{session}','unknown')"),
                format!("INSERT INTO settings(key,value) VALUES('notes:{session}','\"x\"')"),
            ] {
                store.execute_for_test(&row).await?;
            }
            Ok(())
        })
    },
    ends: |store, session| {
        Box::pin(async move {
            let end = "UPDATE note_deliveries SET state='done' WHERE session_id=";
            store.execute_for_test(&format!("{end}'{session}'")).await?;
            Ok(())
        })
    },
    later: |tx, session| {
        let next = "INSERT INTO core_notes_deliveries VALUES(?||'-y',?,'preparing')";
        tx.execute(next, [session, session])?;
        Ok(())
    },
    also_reads: &[],
    with: || false,
};

// ---- Tests ----

#[tokio::test]
async fn one_session_can_always_be_chosen() {
    a_session_can_always_be_chosen(&CASE).await;
}

fn states(rows: &Notes) -> Vec<&str> {
    rows.deliveries.iter().map(|(_, state)| &**state).collect()
}

async fn choose(store: &Store, session: &str, keep: Keep) {
    let shown = store.session_doubt::<NoteTables>(session, &false).await;
    let shown = shown.unwrap().unwrap();
    let accept = shown["accept"].as_str().unwrap();
    let settled = store.choose_session::<NoteTables>(session, keep, accept, &false);
    settled.await.unwrap();
}

async fn in_main(store: &Store, session: &str) -> Notes {
    let (_, pool) = store.by_session::<NoteTables>().unwrap();
    let mut db = sql::acquire(pool).await.unwrap();
    NoteTables::read_main(&mut db, session).await.unwrap()
}

/// X was unknown in the backup, was decided, and the session moved. And Y was about to be
/// sent when the ledger was copied. Neither is sent again after any choice.
#[tokio::test]
async fn an_uncertain_delivery_stays_held_after_a_choice() {
    for keep in [Keep::Main, Keep::Home] {
        let dir = tempfile::tempdir().unwrap();
        let dir = dir.path();
        let (store, ledger) = start(dir).await;
        fill(&CASE, &store, "a").await;
        let before = dir.join("before.sqlite");
        back_up(&store, &before).await;
        (CASE.ends)(&store, "a").await.unwrap();
        move_there::<NoteTables>(&store, dir, "a", true)
            .await
            .unwrap();
        let later = |tx: &CoreTx<'_, NoteTables>| (CASE.later)(tx, "a");
        ledger.core(WriteClass::Control, later).await.unwrap();
        drop((store, ledger));
        put_back(&before, &dir.join("main.sqlite"));

        let (store, ledger) = start(dir).await;
        let doubts = store.recover_sessions::<NoteTables>().await.unwrap();
        assert_eq!(doubts, [("a".to_owned(), ANOTHER_MOVE.to_owned())]);
        choose(&store, "a", keep).await;
        if keep == Keep::Main {
            assert_eq!(states(&in_main(&store, "a").await), [UNKNOWN, UNKNOWN]);
        } else {
            let there = ledger.read(|db| NoteTables::read(db, "a")).unwrap();
            assert_eq!(states(&there), [DONE, UNKNOWN]);
        }
    }
}

/// Every point of a move there and back, in order.
const POINTS: [&str; 9] = [
    "after the move is prepared",
    "after the mark",
    "before the ledger commit",
    "after the ledger commit",
    "after the end is noted",
    "before the main commit",
    "after the mark",
    "after the ledger commit",
    "before the ledger forgets",
];

/// Both files as a crash at each of [`POINTS`] leaves them, and as they are at the end.
async fn crashes(dir: &Path) -> Vec<(PathBuf, PathBuf)> {
    let (store, _ledger) = start(dir).await;
    for session in ["a", "b", "c"] {
        fill(&CASE, &store, session).await;
        (CASE.ends)(&store, session).await.unwrap();
    }
    move_there::<NoteTables>(&store, dir, "b", true)
        .await
        .unwrap();
    let image = |at: usize| {
        let of = move |file: &str| dir.join(format!("{at}-{file}"));
        (of("main.sqlite"), of("home.sqlite3"))
    };
    let mut images = Vec::new();
    for (at, point) in POINTS.into_iter().enumerate() {
        let (main, home) = image(at);
        images.push((main.clone(), home.clone()));
        let from = dir.to_owned();
        let copy = move || {
            for (file, to) in [("main.sqlite", &main), ("home/home.sqlite3", &home)] {
                let db = Connection::open(from.join(file)).unwrap();
                // The way there passes some points a second time at its end.
                if !to.exists() {
                    db.execute("VACUUM INTO ?", [to.to_str().unwrap()]).unwrap();
                }
            }
        };
        let to_home = at < 5;
        let moved = move_there::<NoteTables>(&store, dir, "a", to_home);
        meanwhile_at(point, copy, moved).await.unwrap();
        // Back to where this step begins.
        if at != 4 && at != 8 {
            move_there::<NoteTables>(&store, dir, "a", !to_home)
                .await
                .unwrap();
        }
    }
    images
}

/// After a crash at any point nothing is lost and nobody is asked. If one of the files is
/// from another point, the session is on one side or a person can choose, and the others
/// go on.
#[tokio::test]
async fn both_files_agree_after_a_crash_and_offer_a_choice_after_a_restore() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let images = crashes(dir).await;
    for (one, (main, _)) in images.iter().enumerate() {
        for (other, (_, home)) in images.iter().enumerate() {
            // Each distance once is enough for those that a crash does not leave.
            if one != other && (one + 2 * other) % 3 != 0 {
                continue;
            }
            let name = format!("main {one}, ledger {other}");
            let host = tempfile::tempdir().unwrap();
            let host = host.path();
            std::fs::create_dir(host.join("home")).unwrap();
            put_back(main, &host.join("main.sqlite"));
            put_back(home, &host.join("home/home.sqlite3"));
            let (store, _ledger) = start(host).await;
            let doubts = store.recover_sessions::<NoteTables>().await.unwrap();
            assert!(
                doubts.iter().all(|(session, _)| session == "a"),
                "{name}: {doubts:?}"
            );
            if one == other {
                assert!(doubts.is_empty(), "{name}: {doubts:?}");
            }
            if !doubts.is_empty() {
                let keep = if other % 2 == 0 {
                    Keep::Main
                } else {
                    Keep::Home
                };
                let shown = store.session_doubt::<NoteTables>("a", &false).await;
                let keep = shown
                    .unwrap()
                    .unwrap()
                    .get("home")
                    .map_or(Keep::Main, |_| keep);
                choose(&store, "a", keep).await;
            }
            for session in ["a", "b", "c"] {
                let rows = kept::<NoteTables>(&store, session).await;
                assert_eq!(states(&rows), [DONE], "{name}: {session}");
                assert_eq!(rows.seen.as_deref(), Some("\"x\""), "{name}: {session}");
            }
        }
    }
}

/// The main Store commits its part of a purge first, also of a session in doubt.
#[tokio::test]
async fn a_purge_goes_through_without_a_choice() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    ledger.install_core::<SessionTables>().unwrap();
    for session in ["home", "doubt", "chosen", "stays"] {
        fill(&CASE, &store, session).await;
        (CASE.ends)(&store, session).await.unwrap();
        move_there::<NoteTables>(&store, dir, session, true)
            .await
            .unwrap();
    }
    for session in ["doubt", "chosen"] {
        store
            .change_mark::<NoteTables>(session, Some("home:other"))
            .await
            .unwrap();
    }
    assert_eq!(
        store.recover_sessions::<NoteTables>().await.unwrap().len(),
        2
    );
    choose(&store, "chosen", Keep::Main).await;
    let files = || {
        std::fs::read_dir(dir.join("home/before-choices"))
            .unwrap()
            .count()
    };
    assert_eq!(files(), 1);

    for session in ["home", "doubt", "chosen"] {
        store.delete_session(session).await.unwrap();
    }
    assert_eq!(store.purge_deleted(-1).await.unwrap(), 3);
    // The process ends here. Nobody is asked about them any more.
    assert!(
        store
            .recover_sessions::<NoteTables>()
            .await
            .unwrap()
            .is_empty()
    );
    let none = store.session_doubt::<NoteTables>("doubt", &false).await;
    assert!(none.unwrap().is_none());
    // Something that a person has left there keeps no row, and no other file.
    let kept = dir.join("home/before-choices");
    std::fs::create_dir(kept.join("mine")).unwrap();
    std::fs::write(kept.join("closed.json"), "{}").unwrap();
    let mode = std::fs::Permissions::from_mode(0o0);
    std::fs::set_permissions(kept.join("closed.json"), mode).unwrap();
    for _ in 0..2 {
        assert!(store.forget_purged_session_rows().await.is_err());
        assert_eq!(files(), 2);
    }
    std::fs::remove_dir(kept.join("mine")).unwrap();
    std::fs::remove_file(kept.join("closed.json")).unwrap();
    assert_eq!(store.forget_purged_session_rows().await.unwrap(), 0);
    let left = ledger.read(|db| sessions(db, NoteTables::NAME)).unwrap();
    assert_eq!(left, ["stays"]);
    assert_eq!(
        store.marked_sessions(NoteTables::NAME).await.unwrap(),
        ["stays"]
    );
    let rows = ledger.read(|db| {
        let count = "SELECT count(*) FROM core_notes_deliveries";
        Ok(db.query_row(count, [], |row| row.get::<_, i64>(0))?)
    });
    assert_eq!(rows.unwrap(), 1);

    // In the commit that decides, for a session that its actor has.
    let decide = |tx: &CoreTx<'_, SessionTables>| purge_list::forget(tx, "stays");
    ledger.core(WriteClass::Control, decide).await.unwrap();
    assert!(
        ledger
            .read(|db| sessions(db, NoteTables::NAME))
            .unwrap()
            .is_empty()
    );
}

async fn restore_ledger(ledger: &Ledger, epoch: i64) {
    let restore = move |tx: &CoreTx<'_, SessionTables>| {
        let table = "CREATE TABLE IF NOT EXISTS file_restores(epoch INTEGER PRIMARY KEY)";
        tx.execute(table, [])?;
        Ok(tx.execute("INSERT INTO file_restores VALUES(?)", [epoch])?)
    };
    ledger.core(WriteClass::Control, restore).await.unwrap();
}

/// A move after a restore is as good as one before any. Its commit in the ledger is never
/// one that the next start refuses, also if the process ends right after it.
#[tokio::test]
async fn a_host_that_was_restored_once_asks_only_for_what_had_moved() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    for session in ["old", "a", "b"] {
        fill(&CASE, &store, session).await;
        (CASE.ends)(&store, session).await.unwrap();
    }
    move_there::<NoteTables>(&store, dir, "old", true)
        .await
        .unwrap();
    for epoch in [1, 2] {
        restore_ledger(&ledger, epoch).await;
        let doubts = store.recover_sessions::<NoteTables>().await.unwrap();
        assert_eq!(doubts, [("old".to_owned(), OLDER_COPY.to_owned())]);
        // One in doubt does not keep the others from moving, there and back.
        for point in [
            "after the ledger commit",
            "after the mark",
            "after the end is noted",
        ] {
            let cut = move_there::<NoteTables>(&store, dir, "a", true);
            let _ = failing_at(point, cut).await;
            let doubts = store.recover_sessions::<NoteTables>().await.unwrap();
            assert_eq!(doubts.len(), 1, "{point}: {doubts:?}");
            move_there::<NoteTables>(&store, dir, "a", true)
                .await
                .unwrap();
            assert_eq!(states(&kept::<NoteTables>(&store, "a").await), [DONE]);
            move_there::<NoteTables>(&store, dir, "a", false)
                .await
                .unwrap();
        }
        choose(&store, "old", Keep::Home).await;
        assert!(
            store
                .recover_sessions::<NoteTables>()
                .await
                .unwrap()
                .is_empty()
        );
    }
    move_there::<NoteTables>(&store, dir, "b", true)
        .await
        .unwrap();
    drop((store, ledger));
    let (store, _ledger) = start(dir).await;
    assert!(
        store
            .recover_sessions::<NoteTables>()
            .await
            .unwrap()
            .is_empty()
    );
    assert_eq!(states(&kept::<NoteTables>(&store, "b").await), [DONE]);
}

/// An operation asks for several parts, also when a move has begun to wait meanwhile.
#[tokio::test]
async fn one_operation_asks_for_several_parts_while_a_move_waits() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, _ledger) = start(dir).await;
    for session in ["a", "b"] {
        fill(&CASE, &store, session).await;
        (CASE.ends)(&store, session).await.unwrap();
    }
    let stay = store.sessions_stay().await;
    let mut moved = Box::pin(move_there::<NoteTables>(&store, dir, "a", true));
    assert!(futures::poll!(&mut moved).is_pending());
    for session in ["a", "b"] {
        let here = stay.side_of::<NoteTables>(session).await.unwrap();
        assert!(here.is_none());
    }
    assert!(futures::poll!(&mut moved).is_pending());
    drop(stay);
    moved.await.unwrap();
    let stay = store.sessions_stay().await;
    assert!(stay.side_of::<NoteTables>("a").await.unwrap().is_some());
}

/// Another release can have other SQL for the session of a row.
#[tokio::test]
async fn a_move_replaces_the_fence_of_another_release() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, _ledger) = start(dir).await;
    fill(&CASE, &store, "a").await;
    (CASE.ends)(&store, "a").await.unwrap();
    let old = "CREATE TRIGGER note_deliveries_notes_by_session_update \
         BEFORE UPDATE ON note_deliveries WHEN 0 BEGIN SELECT 1; END";
    store.execute_for_test(old).await.unwrap();
    move_there::<NoteTables>(&store, dir, "a", true)
        .await
        .unwrap();
    let change = store.execute_for_test("UPDATE note_deliveries SET state='x'");
    assert!(change.await.unwrap_err().to_string().contains("have moved"));
}

/// Open work, an older floor and a missing session refuse, and change nothing.
#[tokio::test]
async fn a_session_with_open_work_does_not_move() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    fill(&CASE, &store, "a").await;
    let rows = in_main(&store, "a").await;
    let refused = move_there::<NoteTables>(&store, dir, "a", true).await;
    assert!(refused.unwrap_err().to_string().contains("is open"));
    let missing = move_there::<NoteTables>(&store, dir, "missing", true).await;
    assert!(missing.unwrap_err().to_string().contains("not here"));
    let before = schemas(dir);
    let old = store
        .move_one_session::<NoteTables>("a", true, &dir.join("none"), &[])
        .await;
    assert!(old.unwrap_err().to_string().contains("unverified"));
    assert_eq!(schemas(dir), before);
    assert!(
        store
            .known_sessions::<NoteTables>()
            .await
            .unwrap()
            .is_empty()
    );
    (CASE.ends)(&store, "a").await.unwrap();
    assert_ne!(in_main(&store, "a").await, rows);

    // And it does not come back while something is open there.
    move_there::<NoteTables>(&store, dir, "a", true)
        .await
        .unwrap();
    let later = |tx: &CoreTx<'_, NoteTables>| (CASE.later)(tx, "a");
    ledger.core(WriteClass::Control, later).await.unwrap();
    let refused = move_there::<NoteTables>(&store, dir, "a", false).await;
    assert!(refused.unwrap_err().to_string().contains("is open"));
    let stay = store.sessions_stay().await;
    let here = stay.side_of::<NoteTables>("a").await.unwrap().unwrap();
    assert_eq!(states(&here.rows(NoteTables::read).await.unwrap()).len(), 2);
    let other = store.here::<NoteTables>("a", "other".to_owned()).unwrap();
    assert!(other.rows(NoteTables::read).await.is_err());
    assert!(other.change(NoteTables::clear).await.is_err());
    assert_eq!(states(&here.rows(NoteTables::read).await.unwrap()).len(), 2);
}

/// The main Store has said where the session is, and then the ledger is put back from a
/// copy of the same move.
#[tokio::test]
async fn an_older_copy_of_the_same_move_answers_no_reader() {
    let dir = tempfile::tempdir().unwrap();
    let dir = dir.path();
    let (store, ledger) = start(dir).await;
    fill(&CASE, &store, "a").await;
    (CASE.ends)(&store, "a").await.unwrap();
    move_there::<NoteTables>(&store, dir, "a", true)
        .await
        .unwrap();
    let here = {
        let stay = store.sessions_stay().await;
        stay.side_of::<NoteTables>("a").await.unwrap().unwrap()
    };
    let answers = async || {
        let joined = {
            let here = store
                .here::<NoteTables>("a", here.at.generation.clone())
                .unwrap();
            move |tx: &CoreTx<'_, SessionTables>| here.within(tx).map(drop)
        };
        let answers = [
            here.rows(|_, _| Ok(())).await,
            here.change(|_, _| Ok(())).await,
            ledger.core(WriteClass::Control, joined).await,
        ];
        let errors = answers.map(|answer| answer.err().map(|error| error.to_string()));
        assert!(errors.iter().all(|error| *error == errors[0]), "{errors:?}");
        errors[0].clone()
    };
    assert_eq!(answers().await, None);

    // No start has seen this copy yet, so only its own mark tells.
    let file = Connection::open(dir.join("home/home.sqlite3")).unwrap();
    let live: i64 = file
        .query_row("PRAGMA application_id", [], |row| row.get(0))
        .unwrap();
    file.pragma_update(None, "application_id", SNAPSHOT_ID)
        .unwrap();
    assert!(answers().await.unwrap().contains(OLDER_COPY));
    file.pragma_update(None, "application_id", live).unwrap();
    assert_eq!(answers().await, None);
    // A start has recorded it, and a person deals with it.
    restore_ledger(&ledger, 1).await;
    assert!(answers().await.unwrap().contains(OLDER_COPY));
    choose(&store, "a", Keep::Home).await;
    assert_eq!(answers().await, None);
}
