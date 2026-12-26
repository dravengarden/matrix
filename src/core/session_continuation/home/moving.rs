//! Participants in the session move, under its closed lane. Each takes the
//! caller's transaction so that a binding never moves apart from its receipts.
//! The main Store retains the generation even after a return. While moving,
//! generation names the actor's stay and other names the main Store's stay
//! (before the import or after the return).
use super::*;
use crate::{
    file_origin::{DataFile, Origins},
    ledger_format,
};
use rusqlite::Transaction;

mod recovery;
pub use recovery::{purge, recover};

const KEYS: [&str; 2] = [keys::SESSION_FORK_PREFIX, keys::SESSION_CONTEXT_PREFIX];

pub(super) fn main_rows(db: &Connection, id: &str) -> Result<Rows> {
    let read = |prefix| {
        db.query_row(
            "SELECT value FROM settings WHERE key=?",
            [format!("{prefix}{id}")],
            |row| row.get(0),
        )
        .optional()
    };
    Ok(Rows {
        fork: read(KEYS[0])?,
        context: read(KEYS[1])?,
    })
}

fn install(tx: &Transaction<'_>) -> Result<()> {
    // Retire the old DELETE guard in the same transaction as its replacement.
    tx.execute_batch(
        "DROP TRIGGER IF EXISTS session_context_guard_DELETE;
        CREATE TABLE IF NOT EXISTS session_context_moves(
            session TEXT PRIMARY KEY, owner INTEGER NOT NULL,
            generation TEXT NOT NULL CHECK(length(generation)>0), other TEXT,
            place TEXT NOT NULL CHECK(place IN ('moving','actor','returning','main')),
            CHECK((other IS NOT NULL) = (place IN ('moving','returning'))),
            CHECK(other IS NULL OR (length(other)>0 AND other<>generation))
        ) STRICT;",
    )?;
    if !tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info('session_context_moves') WHERE name='main_epoch')",
        [], |row| row.get::<_,bool>(0),
    )? {
        tx.execute_batch("ALTER TABLE session_context_moves ADD COLUMN main_epoch INTEGER;
                          ALTER TABLE session_context_moves ADD COLUMN ledger_epoch INTEGER;")?;
    }
    for (op, sides) in [
        ("INSERT", &["NEW"][..]),
        ("UPDATE", &["OLD", "NEW"][..]),
        ("DELETE", &["OLD"][..]),
    ] {
        let mut conditions = Vec::new();
        for side in sides {
            for prefix in KEYS {
                conditions.push(format!(
                    "(substr({side}.key,1,{})='{prefix}' AND session=substr({side}.key,{}))",
                    prefix.len(),
                    prefix.len() + 1
                ));
            }
        }
        let condition = conditions.join(" OR ");
        let (guard, fenced) = if op == "DELETE" {
            ("transfer_DELETE", "place IN ('moving','returning')")
        } else {
            (op, "place<>'main'")
        };
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS session_context_guard_{guard} BEFORE {op} ON settings
             WHEN EXISTS(SELECT 1 FROM session_context_moves
                         WHERE {fenced} AND ({condition}))
             BEGIN SELECT RAISE(ABORT,'the session context has moved'); END;"
        ))?;
    }
    Ok(())
}

#[derive(Clone, Copy, PartialEq, Eq)]
struct Epochs {
    main: Option<i64>,
    ledger: Option<i64>,
}

impl Epochs {
    fn observed(origins: &Origins) -> Result<Self> {
        Ok(Self {
            main: origins
                .last_restore(DataFile::Main)
                .context("unobserved main Store")?,
            ledger: origins
                .last_restore(DataFile::Ledger)
                .context("unobserved ledger")?,
        })
    }

    fn read(row: &rusqlite::Row<'_>) -> rusqlite::Result<Self> {
        Ok(Self {
            main: row.get("main_epoch")?,
            ledger: row.get("ledger_epoch")?,
        })
    }
}

/// Install the fence before the mark. The supplied generation is fresh for
/// each attempt, including a repeat of an abandoned move.
pub fn begin(tx: &Transaction<'_>, at: At<'_>, other: &str, origins: &Origins) -> Result<()> {
    let epochs = Epochs::observed(origins)?;
    install(tx)?;
    ensure!(
        !at.session.is_empty()
            && !at.generation.is_empty()
            && !other.is_empty()
            && other != at.generation,
        "missing identity"
    );
    let changed = tx.execute(
        "INSERT INTO session_context_moves VALUES(?,?,?,?,'moving',?,?)
         ON CONFLICT(session) DO UPDATE SET place='moving',owner=excluded.owner,
         other=generation,generation=excluded.generation
         WHERE place='main' AND generation=excluded.other
           AND main_epoch IS excluded.main_epoch AND ledger_epoch IS excluded.ledger_epoch",
        params![
            at.session,
            at.owner,
            at.generation,
            other,
            epochs.main,
            epochs.ledger
        ],
    )?;
    ensure!(changed == 1, "context already marked");
    Ok(())
}

struct Mark {
    epochs: Epochs,
    place: String,
    other: Option<String>,
}

fn mark(db: &Connection, at: At<'_>) -> Result<Mark> {
    Ok(db.query_row(
        "SELECT place,other,main_epoch,ledger_epoch FROM session_context_moves
         WHERE session=? AND owner=? AND generation=?",
        params![at.session, at.owner, at.generation],
        |row| {
            Ok(Mark {
                epochs: Epochs::read(row)?,
                place: row.get(0)?,
                other: row.get(1)?,
            })
        },
    )?)
}

pub fn take(tx: &Tx<'_>, main: &Connection, at: At<'_>, floor: &std::path::Path) -> Result<()> {
    ledger_format::mark_in_use(tx, floor, ledger_format::SESSION_CONTEXT)?;
    import(tx, main, at)
}

pub(super) fn import(tx: &Tx<'_>, main: &Connection, at: At<'_>) -> Result<()> {
    at.check(tx)?;
    let mark = mark(main, at)?;
    ensure!(mark.place == "moving", "no move in progress");
    let rows = main_rows(main, at.session)?;
    rows.settled()?;
    let other = mark.other.context("missing previous generation")?;
    let changed = tx.execute(
        "UPDATE core_session_context_rows SET owner=?,generation=?,place='actor',
         fork=?,context=?,initial=0,returned=NULL
         WHERE session=? AND generation=? AND place='main' AND main_epoch IS ? AND ledger_epoch IS ?",
        params![at.owner,at.generation,rows.fork,rows.context,at.session,other,mark.epochs.main,mark.epochs.ledger],
    )?;
    ensure!(
        changed == 1,
        "missing previous context generation or restore epochs differ"
    );
    Ok(())
}

fn switch(
    tx: &Tx<'_>,
    at: At<'_>,
    from: &str,
    to: &str,
    generation: &str,
    returned: Option<&[u8]>,
) -> Result<()> {
    at.check(tx)?;
    let changed = tx.execute(
        "UPDATE core_session_context_rows SET place=?1,generation=?6,returned=?7,
         fork=CASE WHEN ?1<>'main' THEN fork END,
         context=CASE WHEN ?1<>'main' THEN context END
         WHERE session=?2 AND owner=?3 AND generation=?4 AND place=?5",
        params![
            to,
            at.session,
            at.owner,
            at.generation,
            from,
            generation,
            returned
        ],
    )?;
    ensure!(changed == 1, "context generation changed");
    Ok(())
}

pub fn leave(tx: &Tx<'_>, at: At<'_>) -> Result<()> {
    at.read(tx)?.settled()?;
    switch(tx, at, "actor", "leaving", at.generation, None)
}

fn set(tx: &Transaction<'_>, at: At<'_>, place: &str, other: Option<&str>) -> Result<()> {
    let count = tx.execute(
        "UPDATE session_context_moves SET place=?,other=?,generation=CASE WHEN place='returning' AND ?='main' THEN other ELSE generation END
         WHERE session=? AND owner=? AND generation=?",
        params![place,other,place,at.session, at.owner, at.generation],
    )?;
    ensure!(count == 1, "missing context mark");
    Ok(())
}

pub fn restore_context_rows(
    tx: &Transaction<'_>,
    home: &Connection,
    at: At<'_>,
    next: &str,
) -> Result<()> {
    ensure!(
        !next.is_empty() && next != at.generation,
        "missing return generation"
    );
    ensure!(mark(tx, at)?.place == "actor", "no moved context");
    at.check(home)?;
    let rows = home.query_row(
        "SELECT fork,context FROM core_session_context_rows
         WHERE session=? AND owner=? AND generation=? AND place='leaving'",
        params![at.session, at.owner, at.generation],
        |row| {
            Ok(Rows {
                fork: row.get(0)?,
                context: row.get(1)?,
            })
        },
    )?;
    rows.settled()?;
    // The temporary opening is invisible to every other writer.
    set(tx, at, "main", None)?;
    for (prefix, value) in KEYS.into_iter().zip([&rows.fork, &rows.context]) {
        let key = format!("{prefix}{}", at.session);
        tx.execute("DELETE FROM settings WHERE key=?", [&key])?;
        if let Some(value) = value {
            tx.execute("INSERT INTO settings(key,value) VALUES(?,?)", [&key, value])?;
        }
    }
    ensure!(main_rows(tx, at.session)? == rows, "context copy differs");
    set(tx, at, "returning", Some(next))
}

pub fn finish_return(tx: &Tx<'_>, main: &Connection, at: At<'_>) -> Result<()> {
    let mark = mark(main, at)?;
    ensure!(mark.place == "returning", "missing return mark");
    let next = mark.other.context("missing return generation")?;
    compare(main, tx, at)?;
    let digest = returned_digest(main, at.session)?;
    switch(tx, at, "leaving", "main", &next, Some(&digest))
}

/// The ledger has already dropped both values when a restart completes
/// the return. Keep evidence of exactly what was compared before that.
fn returned_digest(main: &Connection, id: &str) -> Result<Vec<u8>> {
    use sha2::{Digest as _, Sha256};
    let rows = main_rows(main, id)?;
    Ok(Sha256::digest(serde_json::to_vec(&(rows.fork, rows.context))?).to_vec())
}

fn compare(main: &Connection, db: &Connection, at: At<'_>) -> Result<()> {
    let rows = main_rows(main, at.session)?;
    let same: bool = db.query_row(
        "SELECT fork IS ? AND context IS ? FROM core_session_context_rows
         WHERE session=? AND owner=? AND generation=?",
        params![rows.fork, rows.context, at.session, at.owner, at.generation],
        |row| row.get(0),
    )?;
    ensure!(same, "context copy differs");
    Ok(())
}

/// Establish a positive witness before the first move. A missing row is never
/// taken as evidence that an interrupted import failed.
pub fn witness(tx: &Tx<'_>, at: At<'_>, origins: &Origins, floor: &std::path::Path) -> Result<()> {
    ledger_format::mark_in_use(tx, floor, ledger_format::SESSION_CONTEXT)?;
    seed(tx, at, origins)
}

pub(super) fn seed(tx: &Tx<'_>, at: At<'_>, origins: &Origins) -> Result<()> {
    let epochs = Epochs::observed(origins)?;
    at.check(tx)?;
    tx.execute(
        "INSERT INTO core_session_context_rows VALUES(?,?,?,'main',NULL,NULL,1,NULL,?,?)",
        params![
            at.session,
            at.owner,
            at.generation,
            epochs.main,
            epochs.ledger
        ],
    )?;
    Ok(())
}

/// Called for the union of the two sets of sessions. A missing main mark
/// is legal only for a witness before the first move. With the lane closed,
/// commit the ledger repair first, then the main repair. Either can repeat.
fn recover_home(tx: &Tx<'_>, main: &Connection, id: &str) -> Result<()> {
    let (place, generation, owner): (String, String, u64) = tx.query_row(
        "SELECT place,generation,owner FROM core_session_context_rows WHERE session=?",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)),
    )?;
    if place != "leaving" {
        return Ok(());
    }
    let at = At {
        session: id,
        generation: &generation,
        owner,
    };
    let mark = mark(main, at)?;
    ensure!(
        matches!(mark.place.as_str(), "actor" | "returning"),
        "unexpected context mark"
    );
    switch(tx, at, "leaving", "actor", at.generation, None)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Main,
    Actor,
}

fn recover_main(tx: &Transaction<'_>, home: &Connection, id: &str) -> Result<Place> {
    let (place, generation, owner, initial): (String, String, u64, bool) = home.query_row(
        "SELECT place,generation,owner,initial FROM core_session_context_rows WHERE session=?",
        [id],
        |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
    )?;
    let at = At {
        session: id,
        generation: &generation,
        owner,
    };
    let known: Option<(String, String, Option<String>, u64)> = tx
        .query_row(
            "SELECT place,generation,other,owner FROM session_context_moves WHERE session=?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((step, target, other, expected)) = known else {
        ensure!(initial && place == "main", "missing context mark");
        return Ok(Place::Main);
    };
    if place == "main" && step == "moving" && other.as_ref() == Some(&generation) {
        ensure!(
            session_rows::generation(home, id)? == Some(expected),
            "session owner changed during import"
        );
        if initial {
            tx.execute("DELETE FROM session_context_moves WHERE session=?", [id])?;
        } else {
            tx.execute("UPDATE session_context_moves SET place='main',owner=?,generation=?,other=NULL WHERE session=?",
                params![owner,generation,id])?;
        }
        return Ok(Place::Main);
    }
    if place == "main"
        && step == "returning"
        && other.as_ref() == Some(&generation)
        && owner == expected
    {
        let expected: Vec<u8> = home.query_row(
            "SELECT returned FROM core_session_context_rows WHERE session=?",
            [id],
            |row| row.get(0),
        )?;
        ensure!(
            expected == returned_digest(tx, id)?,
            "returned context differs"
        );
        set(
            tx,
            At {
                generation: &target,
                ..at
            },
            "main",
            None,
        )?;
        return Ok(Place::Main);
    }
    ensure!(
        generation == target && owner == expected,
        "context generation differs"
    );
    match (place.as_str(), step.as_str()) {
        ("actor", "moving" | "actor" | "returning") => {
            at.read(home)?;
            if step == "moving" {
                compare(tx, home, at)?;
            }
            if step != "actor" {
                set(tx, at, "actor", None)?;
            }
            Ok(Place::Actor)
        }
        ("main", "main") => Ok(Place::Main),
        _ => anyhow::bail!("the session context needs inspection"),
    }
}

/// Never enumerate from just one side. A restored Store can predate even
/// the table of marks. A missing Home still has to account for every mark.
pub fn sessions_to_check(
    main: &Connection,
    home: &Connection,
) -> Result<std::collections::BTreeSet<String>> {
    let mut ids = std::collections::BTreeSet::<String>::new();
    for (db, table) in [
        (main, "session_context_moves"),
        (home, "core_session_context_rows"),
    ] {
        let exists: bool = db.query_row(
            "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name=?)",
            [table],
            |row| row.get(0),
        )?;
        if exists {
            let mut query = db.prepare(&format!("SELECT session FROM {table}"))?;
            for id in query.query_map([], |row| row.get(0))? {
                ids.insert(id?);
            }
        }
    }
    Ok(ids)
}
