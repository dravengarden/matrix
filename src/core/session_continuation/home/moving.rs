//! Participants in the session move, under its closed lane. Each takes the
//! caller's transaction so that a binding never moves apart from its receipts.
//! The main Store retains the generation even after a return.
use super::*;
use crate::ledger_format;
use rusqlite::Transaction;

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
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS session_context_moves(
            session TEXT PRIMARY KEY, owner INTEGER NOT NULL,
            generation TEXT NOT NULL, previous TEXT,
            place TEXT NOT NULL CHECK(place IN ('moving','actor','returning','main'))
        ) STRICT;",
    )?;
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
        tx.execute_batch(&format!(
            "CREATE TRIGGER IF NOT EXISTS session_context_guard_{op} BEFORE {op} ON settings
             WHEN EXISTS(SELECT 1 FROM session_context_moves
                         WHERE place<>'main' AND ({condition}))
             BEGIN SELECT RAISE(ABORT,'the session context has moved'); END;"
        ))?;
    }
    Ok(())
}

/// Install the fence before the mark. The supplied generation is fresh for
/// each attempt, including a repeat of an abandoned move.
pub fn begin(tx: &Transaction<'_>, at: At<'_>, previous: &str) -> Result<()> {
    install(tx)?;
    ensure!(
        !at.session.is_empty()
            && !at.generation.is_empty()
            && !previous.is_empty()
            && previous != at.generation,
        "missing identity"
    );
    let changed = tx.execute(
        "INSERT INTO session_context_moves VALUES(?,?,?,?,'moving')
         ON CONFLICT(session) DO UPDATE SET place='moving',owner=excluded.owner,
         previous=generation,generation=excluded.generation
         WHERE place='main' AND generation=excluded.previous",
        params![at.session, at.owner, at.generation, previous],
    )?;
    ensure!(changed == 1, "context already marked");
    Ok(())
}

struct Mark {
    place: String,
    previous: Option<String>,
}

fn mark(db: &Connection, at: At<'_>) -> Result<Mark> {
    Ok(db.query_row(
        "SELECT place,previous FROM session_context_moves
         WHERE session=? AND owner=? AND generation=?",
        params![at.session, at.owner, at.generation],
        |row| {
            Ok(Mark {
                place: row.get(0)?,
                previous: row.get(1)?,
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
    {
        let previous = mark.previous.context("missing previous generation")?;
        let removed = tx.execute(
            "DELETE FROM core_session_context_rows
             WHERE session=? AND generation=? AND place='main'",
            [at.session, &previous],
        )?;
        ensure!(removed == 1, "missing previous context generation");
    }
    tx.execute(
        "INSERT INTO core_session_context_rows VALUES(?,?,?,'actor',?,?,0)",
        params![at.session, at.owner, at.generation, rows.fork, rows.context],
    )?;
    Ok(())
}

fn switch(tx: &Tx<'_>, at: At<'_>, from: &str, to: &str) -> Result<()> {
    at.check(tx)?;
    let changed = tx.execute(
        "UPDATE core_session_context_rows SET place=?1,
         fork=CASE WHEN ?1<>'main' THEN fork END,
         context=CASE WHEN ?1<>'main' THEN context END
         WHERE session=?2 AND owner=?3 AND generation=?4 AND place=?5",
        params![to, at.session, at.owner, at.generation, from],
    )?;
    ensure!(changed == 1, "context generation changed");
    Ok(())
}

pub fn leave(tx: &Tx<'_>, at: At<'_>) -> Result<()> {
    at.read(tx)?.settled()?;
    switch(tx, at, "actor", "leaving")
}

fn set(tx: &Transaction<'_>, at: At<'_>, place: &str) -> Result<()> {
    let count = tx.execute(
        "UPDATE session_context_moves SET place=?,previous=NULL
         WHERE session=? AND owner=? AND generation=?",
        params![place, at.session, at.owner, at.generation],
    )?;
    ensure!(count == 1, "missing context mark");
    Ok(())
}

pub fn put_back(tx: &Transaction<'_>, home: &Connection, at: At<'_>) -> Result<()> {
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
    set(tx, at, "main")?;
    for (prefix, value) in KEYS.into_iter().zip([&rows.fork, &rows.context]) {
        let key = format!("{prefix}{}", at.session);
        tx.execute("DELETE FROM settings WHERE key=?", [&key])?;
        if let Some(value) = value {
            tx.execute("INSERT INTO settings(key,value) VALUES(?,?)", [&key, value])?;
        }
    }
    ensure!(main_rows(tx, at.session)? == rows, "context copy differs");
    set(tx, at, "returning")
}

pub fn finish_return(tx: &Tx<'_>, main: &Connection, at: At<'_>) -> Result<()> {
    ensure!(mark(main, at)?.place == "returning", "missing return mark");
    compare(main, tx, at)?;
    switch(tx, at, "leaving", "main")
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
pub fn witness(tx: &Tx<'_>, at: At<'_>, floor: &std::path::Path) -> Result<()> {
    ledger_format::mark_in_use(tx, floor, ledger_format::SESSION_CONTEXT)?;
    seed(tx, at)
}

pub(super) fn seed(tx: &Tx<'_>, at: At<'_>) -> Result<()> {
    at.check(tx)?;
    tx.execute(
        "INSERT INTO core_session_context_rows VALUES(?,?,?,'main',NULL,NULL,1)",
        params![at.session, at.owner, at.generation],
    )?;
    Ok(())
}

/// Called for the union of the two sets of sessions. A missing main mark
/// is legal only for a witness before the first move. With the lane closed,
/// commit the ledger repair first, then the main repair. Either can repeat.
pub fn recover_home(tx: &Tx<'_>, main: &Connection, id: &str) -> Result<()> {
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
    switch(tx, at, "leaving", "actor")
}

#[derive(Debug, PartialEq, Eq)]
pub enum Place {
    Main,
    Actor,
}

pub fn recover_main(tx: &Transaction<'_>, home: &Connection, id: &str) -> Result<Place> {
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
    install(tx)?;
    let known: Option<(String, String, Option<String>, u64)> = tx
        .query_row(
            "SELECT place,generation,previous,owner FROM session_context_moves WHERE session=?",
            [id],
            |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?)),
        )
        .optional()?;
    let Some((step, target, previous, expected)) = known else {
        ensure!(initial && place == "main", "missing context mark");
        return Ok(Place::Main);
    };
    if place == "main" && step == "moving" && previous.as_ref() == Some(&generation) {
        if initial {
            tx.execute("DELETE FROM session_context_moves WHERE session=?", [id])?;
        } else {
            tx.execute("UPDATE session_context_moves SET place='main',owner=?,generation=?,previous=NULL WHERE session=?",
                params![owner,generation,id])?;
        }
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
                set(tx, at, "actor")?;
            }
            Ok(Place::Actor)
        }
        ("main", "returning") => {
            compare(tx, home, at)?;
            set(tx, at, "main")?;
            Ok(Place::Main)
        }
        ("main", "main") => Ok(Place::Main),
        _ => anyhow::bail!("the session context needs inspection"),
    }
}
