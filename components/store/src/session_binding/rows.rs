//! The worker binding of a moved session in the Home ledger. No release makes these
//! tables yet: [`STEP`] joins the steps of `SessionTables` with the reader of
//! `SESSION_STATE`, because a released step can never change.

use std::collections::{BTreeMap, BTreeSet};

use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde_json::Value;

use super::{
    Binding, Login, Release, Stored,
    workers::{Epoch, Workers},
};
use crate::actor_ledger::Connection;
use crate::session_rows::Tx;

pub const STEP: &str = "
    -- Who has the rest of a session's state. No row means the main Store, which never
    -- had to give it away. After a return the row stays, so a generation never comes
    -- again.
    CREATE TABLE core_session_parts(
        session_id TEXT PRIMARY KEY,
        place TEXT NOT NULL CHECK(place IN ('main','actor','leaving')),
        generation INTEGER NOT NULL
    ) STRICT;
    -- What ties the session to its worker. Values of other shapes are JSON.
    CREATE TABLE core_session_bindings(
        session_id TEXT PRIMARY KEY,
        -- Counts the changes, those by a report of the worker too.
        revision INTEGER NOT NULL,
        -- The last operation that changed it. A report of the worker is none.
        operation TEXT,
        agent_no INTEGER NOT NULL,
        provider_version TEXT,
        provider_generation_digest TEXT,
        provider_behavior TEXT,
        provider_auth_generation INTEGER,
        execution_binding TEXT,
        cwd TEXT NOT NULL,
        native_id TEXT,
        colocated_failure TEXT,
        colocated_request_id TEXT,
        cleared_natives TEXT,
        reload_rollback TEXT,
        auth_recovery TEXT,
        update_when_idle TEXT,
        mcp_bindings TEXT
    ) STRICT;
    -- Conversations at the Provider that the session has or had, if they are cleaned up.
    CREATE TABLE core_session_natives(
        session_id TEXT NOT NULL,
        native_id TEXT NOT NULL,
        agent_no INTEGER NOT NULL,
        created_at_ms INTEGER NOT NULL,
        released_at_ms INTEGER,
        cleared_at_ms INTEGER,
        PRIMARY KEY(session_id, native_id)
    ) STRICT;
    CREATE INDEX core_session_natives_id ON core_session_natives(native_id);
    -- Every worker epoch that was seen, for as long as the session is here: one that
    -- was forgotten would look new when it comes back.
    CREATE TABLE core_session_workers(
        session_id TEXT NOT NULL,
        epoch TEXT NOT NULL,
        agent_no INTEGER NOT NULL,
        provider_version TEXT,
        provider_generation_digest TEXT,
        provider_auth_generation INTEGER,
        state TEXT NOT NULL CHECK(state IN ('current','ended','cleared')),
        changed_at_ms INTEGER NOT NULL,
        cwd TEXT NOT NULL,
        -- 0 for the default account: its sign-in has no generation that counts.
        login_counts INTEGER NOT NULL CHECK(login_counts IN (0,1)),
        PRIMARY KEY(session_id, epoch)
    ) STRICT;
    CREATE UNIQUE INDEX core_session_workers_current
        ON core_session_workers(session_id) WHERE state='current';
";

/// Who has the rest of a session's state.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Place {
    Main,
    Actor,
    /// On its way back. Every writer is refused.
    Leaving,
}

impl Place {
    const fn code(self) -> &'static str {
        match self {
            Self::Main => "main",
            Self::Actor => "actor",
            Self::Leaving => "leaving",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Part {
    pub place: Place,
    pub generation: u64,
}

/// # Errors
/// When the ledger cannot be read.
pub fn part(db: &Connection, session: &str) -> Result<Part> {
    let stored = db
        .prepare_cached("SELECT place, generation FROM core_session_parts WHERE session_id=?")?
        .query_row([session], |row| Ok((row.get::<_, String>(0)?, row.get(1)?)))
        .optional()?;
    let Some((code, generation)) = stored else {
        return Ok(Part {
            place: Place::Main,
            generation: 0,
        });
    };
    let mut all = [Place::Main, Place::Actor, Place::Leaving].into_iter();
    let place = all.find(|place| place.code() == code);
    Ok(Part {
        place: place.context("an unknown place of a session's state")?,
        generation,
    })
}

/// The first thing that every writer of these rows asks, in its own commit.
///
/// # Errors
/// When the ledger cannot be read.
pub fn admits(db: &Connection, session: &str, generation: u64) -> Result<bool> {
    let now = part(db, session)?;
    Ok(now.place == Place::Actor && now.generation == generation)
}

/// [`admits`] for a writer that has nothing else to do then.
///
/// # Errors
/// When the ledger does not have the state, or has it since another move.
pub fn check(db: &Connection, session: &str, generation: u64) -> Result<()> {
    ensure!(
        admits(db, session, generation)?,
        "the state of this session is somewhere else"
    );
    Ok(())
}

/// Change who has it.
///
/// # Errors
/// When it is not as `from` says, or the generation would go back.
pub fn change_part(tx: &Tx<'_>, session: &str, from: Part, to: Part) -> Result<()> {
    ensure!(
        part(tx, session)? == from,
        "another move of this session has happened"
    );
    ensure!(to.generation >= from.generation, "a generation goes back");
    tx.execute(
        "INSERT INTO core_session_parts VALUES(?1,?2,?3) ON CONFLICT(session_id)
         DO UPDATE SET place=excluded.place, generation=excluded.generation",
        params![session, to.place.code(), to.generation],
    )?;
    Ok(())
}

/// A conversation of the session at its Provider.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Native {
    pub id: String,
    pub agent_no: i64,
    pub created_at_ms: i64,
    pub released_at_ms: Option<i64>,
    pub cleared_at_ms: Option<i64>,
}

/// Store the binding of a session that has none here. No worker has been seen yet.
///
/// # Errors
/// When it has one already.
pub fn put(tx: &Tx<'_>, session: &str, binding: &Binding, natives: &[Native]) -> Result<()> {
    let first = Stored {
        revision: 1,
        binding: binding.clone(),
    };
    write(tx, session, &first, None, "ABORT")
        .context("the ledger has a binding of this session already")?;
    for native in natives {
        tx.execute(
            "INSERT INTO core_session_natives VALUES(?,?,?,?,?,?)",
            params![
                session,
                native.id,
                native.agent_no,
                native.created_at_ms,
                native.released_at_ms,
                native.cleared_at_ms
            ],
        )?;
    }
    Ok(())
}

pub(crate) fn replace(
    tx: &Tx<'_>,
    session: &str,
    stored: &Stored,
    operation: Option<&str>,
) -> Result<()> {
    write(tx, session, stored, operation, "REPLACE")
}

fn write(
    tx: &Tx<'_>,
    session: &str,
    Stored { revision, binding }: &Stored,
    operation: Option<&str>,
    or: &str,
) -> Result<()> {
    let json = |value: &Option<Value>| value.as_ref().map(Value::to_string);
    tx.prepare_cached(&format!(
        "INSERT OR {or} INTO core_session_bindings(session_id,revision,operation,agent_no,
             provider_version,provider_generation_digest,provider_behavior,
             provider_auth_generation,execution_binding,cwd,native_id,colocated_failure,
             colocated_request_id,cleared_natives,reload_rollback,auth_recovery,
             update_when_idle,mcp_bindings)
         VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
    ))?
    .execute(params![
        session,
        revision,
        operation,
        binding.agent_no,
        binding.release.version,
        binding.release.digest,
        json(&binding.release.behavior),
        binding.auth_generation,
        json(&binding.execution),
        binding.cwd,
        binding.native_id,
        json(&binding.colocated_failure),
        binding.colocated_request,
        json(&binding.cleared_natives),
        json(&binding.reload_rollback),
        json(&binding.auth_recovery),
        json(&binding.update_when_idle),
        json(&binding.mcp),
    ])?;
    Ok(())
}

/// The binding and the last operation that changed it. `None` when the ledger has none.
///
/// # Errors
/// When it cannot be read.
pub fn read(db: &Connection, session: &str) -> Result<Option<(Stored, Option<String>)>> {
    let mut query = db.prepare_cached(
        "SELECT revision,operation,agent_no,provider_version,provider_generation_digest,
             provider_behavior,provider_auth_generation,execution_binding,cwd,native_id,
             colocated_failure,colocated_request_id,cleared_natives,reload_rollback,
             auth_recovery,update_when_idle,mcp_bindings
         FROM core_session_bindings WHERE session_id=?",
    )?;
    let mut rows = query.query([session])?;
    let Some(row) = rows.next()? else {
        return Ok(None);
    };
    let json = |at: usize| -> Result<Option<Value>> {
        let text: Option<String> = row.get(at)?;
        let value = text.map(|text| serde_json::from_str(&text)).transpose();
        value.with_context(|| format!("a value of the binding of {session} is no JSON"))
    };
    let binding = Binding {
        agent_no: row.get(2)?,
        release: Release {
            version: row.get(3)?,
            digest: row.get(4)?,
            behavior: json(5)?,
        },
        auth_generation: row.get(6)?,
        execution: json(7)?,
        cwd: row.get(8)?,
        native_id: row.get(9)?,
        colocated_failure: json(10)?,
        colocated_request: row.get(11)?,
        cleared_natives: json(12)?,
        reload_rollback: json(13)?,
        auth_recovery: json(14)?,
        update_when_idle: json(15)?,
        mcp: json(16)?,
    };
    let stored = Stored {
        revision: row.get(0)?,
        binding,
    };
    Ok(Some((stored, row.get(1)?)))
}

/// # Errors
/// When the ledger cannot be read.
pub fn natives(db: &Connection, session: &str) -> Result<Vec<Native>> {
    let mut query = db.prepare_cached(
        "SELECT native_id,agent_no,created_at_ms,released_at_ms,cleared_at_ms
         FROM core_session_natives WHERE session_id=? ORDER BY native_id",
    )?;
    let rows = query.query_map([session], |row| {
        Ok(Native {
            id: row.get(0)?,
            agent_no: row.get(1)?,
            created_at_ms: row.get(2)?,
            released_at_ms: row.get(3)?,
            cleared_at_ms: row.get(4)?,
        })
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// The agent has the conversation `new` now, and no longer `old`. As in the main Store,
/// a conversation never goes to another agent.
pub(crate) fn track(
    tx: &Tx<'_>,
    session: &str,
    agent_no: i64,
    (old, new): (Option<&str>, Option<&str>),
    now_ms: i64,
) -> Result<()> {
    let changes = [
        (old.filter(|old| new != Some(*old)), Some(now_ms)),
        (new, None),
    ];
    for (id, released_at_ms) in changes {
        let Some(id) = id else { continue };
        let changed = tx
            .prepare_cached(
                "INSERT INTO core_session_natives VALUES(?1,?2,?3,?4,?5,NULL)
                 ON CONFLICT(session_id,native_id) DO UPDATE SET released_at_ms=?5,
                     cleared_at_ms=iif(?5 IS NULL,NULL,cleared_at_ms)
                 WHERE agent_no=excluded.agent_no",
            )?
            .execute(params![session, id, agent_no, now_ms, released_at_ms])?;
        ensure!(changed == 1, "native conversation belongs to another agent");
    }
    Ok(())
}

/// A Clear discarded every conversation of the session.
pub(crate) fn clear_natives(tx: &Tx<'_>, session: &str, now_ms: i64) -> Result<()> {
    tx.execute(
        "UPDATE core_session_natives SET released_at_ms=?2, cleared_at_ms=?2
         WHERE session_id=?1",
        params![session, now_ms],
    )?;
    Ok(())
}

/// Every worker epoch that was seen.
///
/// # Errors
/// When the ledger cannot be read.
pub fn workers(db: &Connection, session: &str) -> Result<Workers> {
    // What a worker started with against what the session has now. Without a binding
    // nothing fits.
    let mut query = db.prepare_cached(
        "SELECT w.epoch, w.state, EXISTS(SELECT 1 FROM core_session_bindings b
             WHERE b.session_id=w.session_id AND b.agent_no=w.agent_no AND b.cwd=w.cwd
               AND b.provider_version IS w.provider_version
               AND b.provider_generation_digest IS w.provider_generation_digest
               AND (NOT w.login_counts
                 OR b.provider_auth_generation IS w.provider_auth_generation))
         FROM core_session_workers w WHERE w.session_id=?",
    )?;
    let rows = query.query_map([session], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    let all = rows.map(|row| {
        let (epoch, code, fits): (String, String, bool) = row?;
        let state = Epoch::of(&code).context("an unknown state of a worker")?;
        let outdated = state == Epoch::Current && !fits;
        Ok((epoch, if outdated { Epoch::Outdated } else { state }))
    });
    all.collect()
}

/// Store what changed from `before` to `after`. A new epoch runs on `binding`, and
/// `login` is that of its launch.
pub(crate) fn put_workers(
    tx: &Tx<'_>,
    session: &str,
    (binding, login): (&Binding, Login),
    (before, after): (&Workers, &Workers),
    now_ms: i64,
) -> Result<()> {
    let mut changed: Vec<_> = after
        .iter()
        .filter(|(epoch, state)| before.get(epoch) != Some(*state))
        .collect();
    // Never two current ones, not even between two statements.
    changed.sort_by_key(|(_, state)| *state == Epoch::Current);
    for (epoch, state) in changed {
        tx.prepare_cached(
            "INSERT INTO core_session_workers VALUES(?,?,?,?,?,?,?,?,?,?)
             ON CONFLICT(session_id,epoch) DO UPDATE SET state=excluded.state,
                 changed_at_ms=excluded.changed_at_ms",
        )?
        .execute(params![
            session,
            epoch,
            binding.agent_no,
            binding.release.version,
            binding.release.digest,
            binding.auth_generation,
            state.code(),
            now_ms,
            binding.cwd,
            login != Login::Default
        ])?;
    }
    Ok(())
}

/// What a purge has to know of the binding, before it deletes the rows.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ForPurge {
    pub execution: Option<Value>,
    pub cwd: String,
    /// By agent, retired ones too. Not those of subagents, which the binding does not
    /// know.
    pub natives: BTreeMap<i64, BTreeSet<String>>,
}

/// # Errors
/// When the ledger has no binding of the session, or it cannot be read. Then nobody
/// knows what would stay behind, so the session cannot be purged.
pub fn for_purge(db: &Connection, session: &str) -> Result<ForPurge> {
    let (stored, _) = read(db, session)?.context("the ledger has no binding of this session")?;
    let binding = stored.binding;
    let mut all: BTreeMap<i64, BTreeSet<String>> = BTreeMap::new();
    let tracked = natives(db, session)?;
    let tracked = tracked
        .into_iter()
        .map(|native| (native.agent_no, native.id));
    for (agent_no, id) in tracked.chain(binding.native_id.map(|id| (binding.agent_no, id))) {
        all.entry(agent_no).or_default().insert(id);
    }
    Ok(ForPurge {
        execution: binding.execution,
        cwd: binding.cwd,
        natives: all,
    })
}

/// Remove the binding, for a return. Who has the state is not changed by this.
///
/// # Errors
/// When a row cannot be removed.
pub fn forget(tx: &Tx<'_>, session: &str) -> Result<()> {
    for table in ["bindings", "natives", "workers"] {
        tx.execute(
            &format!("DELETE FROM core_session_{table} WHERE session_id=?"),
            [session],
        )?;
    }
    Ok(())
}
