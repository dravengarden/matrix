//! The purge of a session that its actor has.
//!
//! One commit of the ledger decides. It removes what the actor has of the session, and
//! notes what the main Store still has to do: which worktree and which conversations at
//! the Provider nobody needs any more. The rows of the main Store do not say that, because
//! those of a moved session can be old. Then the main Store deletes the session and records
//! both, and last the session loses its owner in the ledger. A crash after the first commit
//! leaves the rest to [`Store::finish_purges`].
//!
//! The note of the purge stays. So an older main Store that still has the session cannot
//! bring it back, and nothing is deleted because of it: a person decides.
use std::{collections::BTreeMap, path::Path};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use super::{StorageBackend, Store, worktree_deletions::Worktree};
#[cfg(any(test, feature = "test-support"))]
use crate::store::preferences::faults;
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    session_rows::{self, SessionTables},
    store::{
        eval_sources::pre_delete::begin_purge_of,
        managed_calls::expire_approvals_for_locked_sqlite,
        native_conversation_purges::PurgedSessionNativeScope, observed_sql as sql, session_fence,
        session_marks::generation_of, session_work::moved_purge_guards,
    },
};

/// The name of the actor of a session starts with it.
const ACTOR: &str = "session:";

pub struct PurgeTables;

impl CoreTables for PurgeTables {
    const NAME: &'static str = "purge";
    const STEPS: &'static [&'static str] = &["
        -- Every session that was purged here, for good.
        CREATE TABLE core_purge_sessions(
            session_id TEXT PRIMARY KEY,
            generation INTEGER NOT NULL,
            deleted_at_ms INTEGER NOT NULL,
            -- What the main Store still has to do, as JSON. NULL once it is done.
            rest TEXT,
            at_ms INTEGER NOT NULL
        ) STRICT;
        CREATE INDEX core_purge_open ON core_purge_sessions(session_id)
            WHERE rest IS NOT NULL;
    "];
}

pub type Tx<'a> = CoreTx<'a, PurgeTables>;

/// What the main Store records when it deletes the session. It comes from the rows of the
/// ledger, in the commit that decides.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Rest {
    /// `None` if the session had no worktree of its own, or it is not certain. The main
    /// Store then notes that nothing may be removed for it.
    pub worktree: Option<Worktree>,
    pub natives: Vec<PurgedSessionNativeScope>,
}

/// A session at rest, as the caller found it in the commit that decides.
#[derive(Clone, Debug)]
pub struct AtRest {
    pub rest: Rest,
    /// The revision of the actor whose state said so. A turn since then refuses the purge.
    pub revision: i64,
}

/// A purge that the ledger has decided, and the main Store has not finished.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(super) struct Decided {
    pub session: String,
    generation: u64,
    pub deleted_at_ms: i64,
    pub rest: Rest,
}

fn has_tables(db: &Connection) -> Result<bool> {
    let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema \
         WHERE type='table' AND name='core_purge_sessions')";
    Ok(db.query_row(query, [], |row| row.get(0))?)
}

/// Every session that was purged in this ledger, and whether the main Store has still
/// something to do for it.
///
/// # Errors
/// When the ledger cannot be read.
pub(in crate::store) fn purged(db: &Connection) -> Result<BTreeMap<String, bool>> {
    if !has_tables(db)? {
        return Ok(BTreeMap::new());
    }
    let mut query = db.prepare("SELECT session_id, rest IS NOT NULL FROM core_purge_sessions")?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

fn decided(db: &Connection) -> Result<Vec<Decided>> {
    if !has_tables(db)? {
        return Ok(Vec::new());
    }
    let mut query = db.prepare(
        "SELECT session_id, generation, deleted_at_ms, rest FROM core_purge_sessions
         WHERE rest IS NOT NULL ORDER BY session_id",
    )?;
    let mut rows = query.query([])?;
    let mut found = Vec::new();
    while let Some(row) = rows.next()? {
        let rest: String = row.get(3)?;
        found.push(Decided {
            session: row.get(0)?,
            generation: row.get(1)?,
            deleted_at_ms: row.get(2)?,
            rest: serde_json::from_str(&rest).context("read what a purge has left to do")?,
        });
    }
    Ok(found)
}

/// The owner entry stays, so the rows of the main Store cannot pass for a session of the
/// Hub before they are gone.
fn decide(tx: &Tx<'_>, purge: &Decided, revision: i64, at_ms: i64) -> Result<()> {
    let id = &purge.session;
    ensure!(
        session_rows::generation(tx, id)? == Some(purge.generation),
        "another move of this session has happened"
    );
    let transfer: bool = tx.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_session_transfers WHERE session_id=? AND ended=0)",
        [id],
        |row| row.get(0),
    )?;
    ensure!(!transfer, "a draft is on its way to or from this session");
    tx.end_actor(&format!("{ACTOR}{id}"), revision)?;
    tx.execute(
        "INSERT INTO core_purge_sessions VALUES(?,?,?,?,?)",
        params![
            id,
            purge.generation,
            purge.deleted_at_ms,
            serde_json::to_string(&purge.rest)?,
            at_ms
        ],
    )?;
    session_rows::forget(&tx.of::<SessionTables>(), id)
}

/// What the main Store has of a session whose purge is decided.
enum Left {
    /// The very session of the decision.
    Row,
    /// It has noted this purge.
    Nothing,
}

async fn left(db: &mut sqlx::SqliteConnection, purge: &Decided) -> Result<Left> {
    let (row, noted, mark): (Option<Option<i64>>, bool, Option<String>) = {
        let row = sql::query_scalar("SELECT deleted_at_ms FROM sessions WHERE id=$1")
            .bind(&purge.session)
            .fetch_optional(&mut *db)
            .await?;
        let noted =
            sql::query_scalar("SELECT EXISTS(SELECT 1 FROM session_purges WHERE session_id=$1)")
                .bind(&purge.session)
                .fetch_one(&mut *db)
                .await?;
        let mark = sql::query_scalar("SELECT value FROM settings WHERE key=$1")
            .bind(format!("{}{}", session_fence::MARK, purge.session))
            .fetch_optional(&mut *db)
            .await?;
        (row, noted, mark)
    };
    match (row, noted, mark) {
        (None, true, None) => Ok(Left::Nothing),
        (Some(deleted), false, Some(mark))
            if deleted == Some(purge.deleted_at_ms)
                && generation_of(&mark) == Some(purge.generation) =>
        {
            Ok(Left::Row)
        }
        _ => bail!(
            "the main Store is not the one in which this session was deleted; nothing of it \
             is removed"
        ),
    }
}

async fn read<T: Send + 'static>(
    ledger: &Ledger,
    read: impl FnOnce(&Connection) -> Result<T> + Send + 'static,
) -> Result<T> {
    let ledger = ledger.clone();
    spawn_blocking(move || ledger.read(read)).await?
}

impl Store {
    /// Purge a deleted session that its actor has. `rest` is called in the commit that
    /// decides, which also ends the actor. It refuses when the session is not at rest or
    /// something about it is not certain, and it may not wait for the main Store, which is
    /// locked meanwhile. `false`: its time is not over, or work keeps it.
    ///
    /// # Errors
    /// Before the decision nothing has changed, and `LedgerBusy` asks for another try
    /// later. After it, [`Store::finish_purges`] goes on.
    pub async fn purge_moved(
        &self,
        ledger: &Ledger,
        session: &str,
        retention_days: i64,
        rest: impl FnOnce(&Tx<'_>, u64) -> Result<AtRest> + Send + 'static,
    ) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        ensure!(
            self.every_session_held().is_none(),
            "all sessions are held, so none is purged"
        );
        let now_ms = chrono::Utc::now().timestamp_millis();
        let moved = self.moved_work(None, now_ms).await?;
        let Some((mut tx, _)) = Box::pin(begin_purge_of(self, &db.pool, session)).await? else {
            return Ok(false);
        };
        let ids = [session.to_owned()];
        expire_approvals_for_locked_sqlite(&mut tx, &ids, now_ms).await?;
        let due: Option<(i64, String)> = sql::query_as(&format!(
            "SELECT deleted_at_ms, mark.value FROM sessions \
             JOIN settings AS mark ON mark.key = '{}' || sessions.id \
             WHERE id = $1 AND deleted_at_ms IS NOT NULL \
             AND COALESCE(purge_after_at_ms, deleted_at_ms + $2) <= $3 {}",
            session_fence::MARK,
            moved_purge_guards(&moved)
        ))
        .bind(session)
        .bind(retention_days.saturating_mul(86_400_000))
        .bind(now_ms)
        .fetch_optional(&mut *tx)
        .await
        .context("look whether a moved session can be purged")?;
        let Some((deleted_at_ms, mark)) = due.filter(|_| !moved.keeps().contains(session)) else {
            return Ok(false);
        };
        let generation = generation_of(&mark);
        let generation = generation.context("this session is moving, or it is held")?;
        let mut purge = Decided {
            session: session.to_owned(),
            generation,
            deleted_at_ms,
            rest: Rest::default(),
        };
        let done = {
            let mut purge = purge.clone();
            // The main Store is locked, so this may not stand in line.
            ledger.core_now::<PurgeTables, _>(move |tx| {
                let at_rest = rest(tx, generation)?;
                purge.rest = at_rest.rest;
                decide(tx, &purge, at_rest.revision, now_ms)?;
                #[cfg(any(test, feature = "test-support"))]
                faults::hit("inside the purge commit")?;
                Ok(())
            })
        };
        let done = done.await;
        // Whatever the commit reported, the ledger tells whether it happened.
        let stored = read(ledger, decided).await?.into_iter();
        let Some(stored) = stored.into_iter().find(|entry| entry.session == session) else {
            done?;
            bail!("the commit did not decide the purge");
        };
        purge.rest.clone_from(&stored.rest);
        ensure!(
            stored == purge,
            "the ledger has another purge of this session"
        );
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the purge commit")?;
        self.finish(ledger, tx, &purge, now_ms).await?;
        Ok(true)
    }

    /// Go on with every purge that the ledger has decided. Repeating it does no harm. One
    /// that cannot go on stays as it is, with the reason in the log. Returns how many are
    /// finished.
    ///
    /// # Errors
    /// When the ledger cannot be read.
    pub async fn finish_purges(&self, ledger: &Ledger) -> Result<usize> {
        if self.every_session_held().is_some() {
            return Ok(0);
        }
        let mut finished = 0;
        for purge in read(ledger, decided).await? {
            match self.go_on(ledger, &purge).await {
                Ok(()) => finished += 1,
                Err(error) => tracing::error!(
                    session = %purge.session,
                    error = %format_args!("{error:#}"),
                    "the purge of a session cannot be finished"
                ),
            }
        }
        Ok(finished)
    }

    async fn go_on(&self, ledger: &Ledger, purge: &Decided) -> Result<()> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only a SQLite Store has a ledger")
        };
        let now_ms = chrono::Utc::now().timestamp_millis();
        let mut tx = sql::begin(&db.pool).await?;
        let found = left(&mut tx, purge).await?;
        tx.rollback().await?;
        if matches!(found, Left::Nothing) {
            return end(ledger, purge).await;
        }
        let ready = Box::pin(begin_purge_of(self, &db.pool, &purge.session)).await?;
        let (tx, _) = ready.context("its transcript cannot be read now")?;
        self.finish(ledger, tx, purge, now_ms).await
    }

    /// The part of the main Store, in one commit, and the end in the ledger.
    async fn finish(
        &self,
        ledger: &Ledger,
        mut tx: sqlx::Transaction<'_, sqlx::Sqlite>,
        purge: &Decided,
        now_ms: i64,
    ) -> Result<()> {
        // Another one can have done it since.
        if matches!(left(&mut tx, purge).await?, Left::Row) {
            session_fence::open(&mut tx, &purge.session).await?;
            super::sqlite::delete_decided_sqlite(&mut tx, purge, now_ms).await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("inside the purge of the main Store")?;
        }
        sql::commit(tx).await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the purge of the main Store")?;
        end(ledger, purge).await
    }
}

/// The main Store has done its part.
async fn end(ledger: &Ledger, purge: &Decided) -> Result<()> {
    let (session, generation) = (purge.session.clone(), purge.generation);
    ledger
        .core::<PurgeTables, _>(WriteClass::Control, move |tx| {
            tx.execute(
                "UPDATE core_purge_sessions SET rest=NULL WHERE session_id=? AND generation=?",
                params![session, generation],
            )?;
            session_rows::disown(&tx.of::<SessionTables>(), &session, generation)
        })
        .await
        .context("end a purge in the ledger")
}

/// Every purge in the ledger under `home`, before anything has opened it.
pub(in crate::store) fn purged_under(home: &Path) -> Result<BTreeMap<String, bool>> {
    match crate::store::ledger_place::open_read_only(home)? {
        Some(db) => purged(&db),
        None => Ok(BTreeMap::new()),
    }
}

#[cfg(test)]
#[path = "moved_purge_tests.rs"]
mod tests;
