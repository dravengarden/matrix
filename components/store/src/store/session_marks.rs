//! Which sessions have left the main Store for an actor in the Home ledger.
//!
//! The ledger decides who has a session. The main Store keeps a mark beside the
//! rows that a session leaves behind, so that a start never takes them for the
//! session, also when it cannot read the ledger:
//!
//! - "moving": the rows here are complete, and only the ledger can tell who has
//!   the session. Written before the commit in the ledger, on both ways.
//! - "moved": the rows here are old.
//! - "held": the two databases contradicted each other. It stays until a person
//!   settles it, because either side may be the wrong one.
//!
//! No mark means that the Hub has the session.
use std::{
    collections::{BTreeMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        OnceLock,
        atomic::{AtomicBool, Ordering},
    },
    time::Duration,
};

use anyhow::{Context as _, Result, anyhow, bail, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

#[cfg(any(test, feature = "test-support"))]
use super::preferences::faults;
use super::{
    StorageBackend, Store, observed_sql as sql,
    plugin_operations::UNINSTALL_RUNS,
    session_fence::{self, MARK},
    session_lineage::moved_purge::{Purged, RECEIPT, purged_under, receipt_of},
    sqlite::SqliteStorage,
};
use crate::{actor_ledger::Ledger, ledger_format};
use hold::Look;

pub(in crate::store) mod agents;
pub mod births;
mod hold;
mod settle;
pub use settle::Side;

/// A purge keeps a session with a mark: its actor has to go first.
pub(super) const NO_MARK: &str = " AND NOT EXISTS (SELECT 1 FROM settings AS mark \
     WHERE mark.key = 'session_ledger:session:' || sessions.id)";

/// Before the ID of a session whose details and worker binding move or have moved,
/// whatever the value says. Its native conversations in the main Store may be old then.
/// Nothing writes this mark yet.
pub(in crate::store) const STATE_MARK: &str = "session_ledger:state:";

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "state", rename_all = "snake_case", deny_unknown_fields)]
enum Mark {
    Moving { generation: u64 },
    Moved { generation: u64 },
    Held { reason: String },
}

/// Whether this mark says that the actor has the session, and nothing is on its way.
pub(in crate::store) fn has_moved(mark: &str) -> bool {
    matches!(serde_json::from_str(mark), Ok(Mark::Moved { .. }))
}

/// The number of the move that this mark ends.
pub(in crate::store) fn generation_of(mark: &str) -> Option<u64> {
    match serde_json::from_str(mark) {
        Ok(Mark::Moved { generation }) => Some(generation),
        _ => None,
    }
}

/// A session that the Hub must not restore from its rows in the main Store.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum LeftOut {
    /// Its actor has it.
    Moved { generation: u64 },
    /// For this reason nobody may act for it.
    Unavailable(String),
}

/// What the start found out, for the restore that follows.
#[derive(Default)]
pub(super) struct AtStart {
    left_out: parking_lot::RwLock<Option<BTreeMap<String, LeftOut>>>,
    /// The ledger for [`agents`]. It is there before the purges may go on in it.
    agents_ledger: OnceLock<Ledger>,
    /// This Controller runs the actors of sessions.
    runs_actors: AtomicBool,
    /// Why no session at all may act, see [`hold`].
    hold: parking_lot::RwLock<Option<String>>,
    /// The file with the reader floor of the host.
    floor: parking_lot::RwLock<Option<PathBuf>>,
    /// The ledger of the open Home, see [`Store::open_session_ledger`].
    ledger: OnceLock<Ledger>,
}

impl AtStart {
    /// The ledger of this Home, once it is open.
    pub(super) fn ledger(&self) -> Option<&Ledger> {
        self.ledger.get()
    }

    pub(super) fn floor(&self) -> Option<PathBuf> {
        self.floor.read().clone()
    }

    #[cfg(any(test, feature = "test-support"))]
    pub(super) fn set_floor(&self, floor: PathBuf) {
        *self.floor.write() = Some(floor);
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Owner {
    Hub,
    Actor(u64),
}

type Owners = BTreeMap<String, Owner>;

/// Why a session is left out that the ledger has purged.
const PURGE_GOES_ON: &str = "this session is being deleted";
const PURGED: &str = "this session was deleted for good, but the main Store does not agree; it may be another copy. \
     A person can say that it stays deleted";

fn has_owners(db: &Connection) -> Result<bool> {
    let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema \
         WHERE type='table' AND name='core_session_owners')";
    Ok(db.query_row(query, [], |row| row.get(0))?)
}

fn owner_of((owner, generation): (String, u64)) -> Result<Owner> {
    match owner.as_str() {
        "hub" => Ok(Owner::Hub),
        "actor" => Ok(Owner::Actor(generation)),
        _ => bail!("the ledger names an owner that this release does not know"),
    }
}

/// Every session that the ledger knows, and whether it is in use with sessions.
/// None: there is no ledger.
fn read_owners(home: &Path) -> Result<Option<(Owners, bool)>> {
    let path = home.join("home.sqlite3");
    if !path.try_exists()? {
        return Ok(None);
    }
    let db = Connection::open_with_flags(path, OpenFlags::SQLITE_OPEN_READ_ONLY)?;
    db.busy_timeout(Duration::from_secs(5))?;
    let reader = ledger_format::required_reader(&db)?;
    let in_use = reader.is_some_and(|reader| reader >= ledger_format::SESSIONS);
    if !has_owners(&db)? {
        return Ok(Some((Owners::new(), in_use)));
    }
    let mut query = db.prepare("SELECT session_id, owner, generation FROM core_session_owners")?;
    let rows = query.query_map([], |row| Ok((row.get(0)?, (row.get(1)?, row.get(2)?))))?;
    let owners = rows.map(|row| {
        let (id, owner) = row?;
        Ok((id, owner_of(owner)?))
    });
    let owners = owners.collect::<Result<Owners>>()?;
    let has_sessions = in_use || !owners.is_empty();
    Ok(Some((owners, has_sessions)))
}

/// The owner in the open ledger, and how often the session has moved to it.
async fn ask(ledger: &Ledger, session_id: &str) -> Result<(Owner, u64)> {
    let (ledger, id) = (ledger.clone(), session_id.to_owned());
    let row = spawn_blocking(move || ledger.read(|db| owner_in(db, &id)))
        .await?
        .context("ask the ledger who has the session")?;
    Ok(row.unwrap_or((Owner::Hub, 0)))
}

/// `None` when the ledger does not know the session.
fn owner_in(db: &Connection, session_id: &str) -> Result<Option<(Owner, u64)>> {
    if !has_owners(db)? {
        return Ok(None);
    }
    let query = "SELECT owner, generation FROM core_session_owners WHERE session_id=?";
    let row: Option<(String, u64)> = db
        .query_row(query, [session_id], |row| Ok((row.get(0)?, row.get(1)?)))
        .optional()?;
    row.map(|(owner, generation)| Ok((owner_of((owner, generation))?, generation)))
        .transpose()
}

/// What the start does with a mark.
#[derive(Debug, PartialEq, Eq)]
enum Change {
    Nothing,
    Remove,
    Write(Mark),
}

/// What the start makes of one session.
#[derive(Debug, PartialEq, Eq)]
struct Verdict {
    change: Change,
    left_out: Option<LeftOut>,
}

fn held(reason: String) -> Verdict {
    Verdict {
        change: Change::Write(Mark::Held {
            reason: reason.clone(),
        }),
        left_out: Some(LeftOut::Unavailable(reason)),
    }
}

/// Compare a mark with a ledger that could be read.
fn compare(mark: Option<&Mark>, owner: Option<Owner>) -> Verdict {
    let unavailable = |reason: String| Verdict {
        change: Change::Nothing,
        left_out: Some(LeftOut::Unavailable(reason)),
    };
    match (mark, owner) {
        (None, None | Some(Owner::Hub)) => Verdict {
            change: Change::Nothing,
            left_out: None,
        },
        // Without this mark a later start that cannot read the ledger would
        // restore the old rows.
        (None, Some(Owner::Actor(_))) => held(
            "the ledger gives this session to an actor, but the main Store has no mark of a move"
                .to_owned(),
        ),
        (Some(Mark::Held { reason }), _) => unavailable(reason.clone()),
        (Some(Mark::Moving { .. }), None | Some(Owner::Hub)) => Verdict {
            change: Change::Remove,
            left_out: None,
        },
        (
            Some(mark @ (Mark::Moving { generation } | Mark::Moved { generation })),
            Some(Owner::Actor(has)),
        ) if *generation == has => Verdict {
            change: match mark {
                Mark::Moving { .. } => Change::Write(Mark::Moved { generation: has }),
                _ => Change::Nothing,
            },
            left_out: Some(LeftOut::Moved { generation: has }),
        },
        (
            Some(Mark::Moving { generation } | Mark::Moved { generation }),
            Some(Owner::Actor(has)),
        ) => unavailable(format!(
            "the main Store knows move {generation} of this session, and the ledger move {has}"
        )),
        // The right ledger may come back, so the mark stays as it is.
        (Some(Mark::Moved { .. }), None | Some(Owner::Hub)) => unavailable(
            "this session has moved to an actor, but the ledger does not give it to one".to_owned(),
        ),
    }
}

/// It reads before it writes. SQLite refuses that at once, without waiting, when
/// another connection has written since the read.
async fn begin(db: &SqliteStorage) -> Result<sqlx::Transaction<'static, sqlx::Sqlite>> {
    Ok(sql::begin_with(&db.pool, "BEGIN IMMEDIATE").await?)
}

/// The only place that changes a mark, so that the fence is always there.
async fn write_mark(
    db: &mut sqlx::SqliteConnection,
    session_id: &str,
    mark: Option<&Mark>,
) -> Result<()> {
    let key = format!("{MARK}{session_id}");
    let query = match mark {
        Some(mark) => {
            // The start may write the first mark that this Store ever had.
            session_fence::install(db).await?;
            sql::query(
                "INSERT INTO settings (key, value) VALUES ($1, $2) \
                     ON CONFLICT(key) DO UPDATE SET value=excluded.value",
            )
            .bind(key)
            .bind(serde_json::to_string(mark)?)
        }
        None => sql::query("DELETE FROM settings WHERE key=$1").bind(key),
    };
    query
        .execute(&mut *db)
        .await
        .context("write the mark of a moved session")?;
    if mark.is_none() {
        settle::forget_pause(db, session_id).await?;
    }
    Ok(())
}

impl Store {
    fn marks_in(&self) -> Result<&SqliteStorage> {
        match &self.backend {
            StorageBackend::Sqlite(db) => Ok(db),
            StorageBackend::Postgres(_) => bail!("only a SQLite Store has a ledger"),
        }
    }

    /// Whether the session has a mark of any kind.
    pub(super) async fn has_session_mark(&self, session_id: &str) -> Result<bool> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(false);
        };
        sql::query_scalar("SELECT EXISTS(SELECT 1 FROM settings WHERE key = $1)")
            .bind(format!("{MARK}{session_id}"))
            .fetch_one(&db.pool)
            .await
            .context("look for the mark of a session")
    }

    async fn session_marks(&self) -> Result<BTreeMap<String, Mark>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(BTreeMap::new());
        };
        let rows: Vec<(String, String)> =
            sql::query_as("SELECT key, value FROM settings WHERE substr(key, 1, length($1)) = $1")
                .bind(MARK)
                .fetch_all(&db.pool)
                .await
                .context("read the marks of moved sessions")?;
        let marks = rows.into_iter().map(|(key, value)| {
            let id = key[MARK.len()..].to_owned();
            let mark = serde_json::from_str(&value)
                .with_context(|| format!("the mark of the moved session {id} is unreadable"))?;
            Ok((id, mark))
        });
        marks.collect()
    }

    async fn mark_session(&self, session_id: &str, mark: Option<&Mark>) -> Result<()> {
        let mut tx = begin(self.marks_in()?).await?;
        write_mark(&mut tx, session_id, mark).await?;
        sql::commit(tx).await?;
        Ok(())
    }

    /// Give a session to its actor. `commit` gets the number of this move. It
    /// stores the state of the session in the ledger, and in the same commit
    /// makes the actor its owner. When this returns Ok, the ledger has the
    /// session, and the actor may act.
    ///
    /// # Errors
    /// The Hub still has the session, unless the ledger could not be asked. The
    /// next start settles that.
    pub async fn move_session<F: Future<Output = Result<()>> + Send>(
        &self,
        ledger: &Ledger,
        session_id: &str,
        commit: impl FnOnce(u64) -> F + Send,
    ) -> Result<()> {
        let db = self.marks_in()?;
        let (owner, before) = ask(ledger, session_id).await?;
        ensure!(owner == Owner::Hub, "an actor has this session already");
        self.end_release().await?;
        let generation = before + 1;
        let mut tx = begin(db).await?;
        session_fence::install(&mut tx).await?;
        let uninstall = sql::query_scalar::<_, bool>(UNINSTALL_RUNS).bind(session_id);
        ensure!(
            !uninstall.fetch_one(&mut *tx).await?,
            "the plugin of this session is being uninstalled"
        );
        let marked = sql::query(
            "INSERT INTO settings (key, value) VALUES ($1, $2) ON CONFLICT(key) DO NOTHING",
        )
        .bind(format!("{MARK}{session_id}"))
        .bind(serde_json::to_string(&Mark::Moving { generation })?)
        .execute(&mut *tx)
        .await
        .context("write the mark of a session that moves")?;
        ensure!(
            marked.rows_affected() == 1,
            "the session has a mark of another move"
        );
        sql::commit(tx).await?;
        let done = async {
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the session mark")?;
            commit(generation).await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the session commit")?;
            Ok(())
        };
        self.settle_move(ledger, session_id, generation, done.await, true)
            .await
    }

    /// Give a session back to the Hub. `export` makes the rows of the main Store
    /// the current ones. `commit` makes the Hub its owner in the ledger.
    ///
    /// # Errors
    /// The actor still has the session, unless the ledger could not be asked.
    /// The next start settles that.
    pub async fn return_session(
        &self,
        ledger: &Ledger,
        session_id: &str,
        export: impl Future<Output = Result<()>> + Send,
        commit: impl Future<Output = Result<()>> + Send,
    ) -> Result<()> {
        let (owner, generation) = ask(ledger, session_id).await?;
        ensure!(
            owner == Owner::Actor(generation),
            "no actor has this session"
        );
        let mark = self.session_marks().await?.remove(session_id);
        ensure!(
            mark == Some(Mark::Moved { generation }),
            "the main Store and the ledger do not agree about this session"
        );
        export.await?;
        #[cfg(any(test, feature = "test-support"))]
        faults::hit("after the session export")?;
        self.mark_session(session_id, Some(&Mark::Moving { generation }))
            .await?;
        let done = async {
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the return mark")?;
            commit.await?;
            #[cfg(any(test, feature = "test-support"))]
            faults::hit("after the return commit")?;
            Ok(())
        };
        self.settle_move(ledger, session_id, generation, done.await, false)
            .await
    }

    /// The last step of a move, on either way: the ledger tells whether its
    /// commit happened, whatever the commit reported.
    async fn settle_move(
        &self,
        ledger: &Ledger,
        session_id: &str,
        generation: u64,
        done: Result<()>,
        to_actor: bool,
    ) -> Result<()> {
        let (owner, _) = ask(ledger, session_id).await?;
        let has = match owner {
            Owner::Hub => None,
            Owner::Actor(has) if has == generation => Some(Mark::Moved { generation }),
            Owner::Actor(has) => bail!("the ledger has move {has} of this session"),
        };
        self.mark_session(session_id, has.as_ref()).await?;
        if has.is_some() == to_actor {
            if let Err(error) = done {
                tracing::warn!(session = %session_id, error = %format!("{error:#}"), "the session moved, and its commit reported an error");
            }
            return Ok(());
        }
        done.and_then(|()| {
            Err(anyhow!(
                "the commit did not change the owner of the session"
            ))
        })
    }

    /// The Home is open. Purges go on in its ledger, and it is asked who uses a
    /// conversation of a Provider.
    pub fn open_session_ledger(&self, ledger: &Ledger) {
        let _ = self.moved.sessions.ledger.set(ledger.clone());
    }

    /// Compare the marks with the ledger, before anything reads a session.
    /// `home` is the state directory of the configured Home. A ledger that
    /// cannot be read makes the sessions with a mark unavailable, not the start.
    /// `floor` is the reader floor of the host: see [`hold`].
    ///
    /// # Errors
    /// When the marks cannot be read. Without them every session may be an old
    /// one.
    pub async fn settle_session_marks(
        &self,
        home: Option<PathBuf>,
        floor: Option<&Path>,
    ) -> Result<()> {
        *self.moved.sessions.floor.write() = floor.map(Path::to_owned);
        let births = self.settle_births().await?;
        let marks = self.session_marks().await?;
        // A Store that never had a ledger is no evidence of anything.
        let sqlite = matches!(self.backend, StorageBackend::Sqlite(_));
        let unreadable = |reason: String, gone| Look::Unreadable { reason, gone };
        let mut purges = BTreeMap::new();
        let read = |home: PathBuf| anyhow::Ok((read_owners(&home)?, purged_under(&home)?));
        let (owners, look) = match home.filter(|_| sqlite) {
            Some(home) => match spawn_blocking(move || read(home)).await? {
                Ok((Some((owners, has_sessions)), noted)) => {
                    purges = noted;
                    (owners, Look::Readable { has_sessions })
                }
                Ok((None, _)) => (
                    Owners::new(),
                    unreadable("there is no ledger".to_owned(), true),
                ),
                Err(error) => {
                    let reason = format!("the ledger cannot be read: {error:#}");
                    (Owners::new(), unreadable(reason, false))
                }
            },
            None => (
                Owners::new(),
                unreadable("no ledger is configured".to_owned(), true),
            ),
        };
        if sqlite {
            self.settle_hold(&look, floor)
                .await
                .context("whether any session may act")?;
        }
        let mut left_out = BTreeMap::new();
        match look {
            Look::Unreadable { reason, .. } => {
                for (id, mark) in marks {
                    let reason = match mark {
                        Mark::Held { reason } => reason,
                        _ => reason.clone(),
                    };
                    left_out.insert(id, LeftOut::Unavailable(reason));
                }
            }
            Look::Readable { .. } => {
                let back = self.settle_purged(&purges, &marks).await?;
                left_out.extend(back);
                let ids: HashSet<&String> = marks.keys().chain(owners.keys()).collect();
                for id in ids {
                    if purges.contains_key(id) {
                        continue;
                    }
                    let (mark, owner) = (marks.get(id), owners.get(id).copied());
                    if births.contains(id) && births::may_finish(mark, owner) {
                        // The start finishes it once the ledger is open.
                        left_out.insert(id.clone(), LeftOut::Moved { generation: 1 });
                        continue;
                    }
                    let verdict = compare(mark, owner);
                    let mut out = verdict.left_out;
                    let changed = match verdict.change {
                        Change::Nothing => Ok(()),
                        Change::Remove => self.mark_session(id, None).await,
                        Change::Write(mark) => self.mark_session(id, Some(&mark)).await,
                    };
                    if let Err(error) = changed {
                        // What the next start will read is not known.
                        out = Some(LeftOut::Unavailable(format!("{error:#}")));
                    }
                    if let Some(out) = out {
                        left_out.insert(id.clone(), out);
                    }
                }
            }
        }
        for (id, out) in &left_out {
            if let LeftOut::Unavailable(reason) = out {
                tracing::error!(session = %id, %reason, "a moved session is unavailable");
            }
        }
        *self.moved.sessions.left_out.write() = Some(left_out);
        Ok(())
    }

    /// The sessions that the ledger has purged. While the main Store has a part to do, it has
    /// the very session that was deleted, with the mark of its move. After that it has the
    /// receipt of this purge and nothing else. Anything else can only come from another copy,
    /// also one that never knew the session, or that has purged it on its own. So a person
    /// decides, and until then nothing may use or delete what is there.
    async fn settle_purged(
        &self,
        purges: &BTreeMap<String, Purged>,
        marks: &BTreeMap<String, Mark>,
    ) -> Result<BTreeMap<String, LeftOut>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            return Ok(BTreeMap::new());
        };
        let ids = serde_json::to_string(&purges.keys().collect::<Vec<_>>())?;
        let found: Vec<(String, bool, Option<i64>, Option<String>)> = sql::query_as(
            "SELECT ids.value, row.id IS NOT NULL, row.deleted_at_ms, receipt.value \
             FROM json_each($1) AS ids LEFT JOIN sessions AS row ON row.id=ids.value \
             LEFT JOIN settings AS receipt ON receipt.key=$2 || ids.value",
        )
        .bind(ids)
        .bind(RECEIPT)
        .fetch_all(&db.pool)
        .await
        .context("look for sessions that the ledger has purged")?;
        let mut left_out = BTreeMap::new();
        for (id, row, deleted_at_ms, receipt) in found {
            let Some(purge) = purges.get(&id) else {
                continue;
            };
            let mark = marks.get(&id);
            let moved = Mark::Moved {
                generation: purge.generation,
            };
            let before = purge.goes_on
                && deleted_at_ms == Some(purge.deleted_at_ms)
                && receipt.is_none()
                && mark == Some(&moved);
            let after = !row && receipt == Some(receipt_of(&purge.decision)) && mark.is_none();
            if before || (purge.goes_on && after) {
                left_out.insert(id, LeftOut::Unavailable(PURGE_GOES_ON.to_owned()));
            } else if !after {
                let held = Mark::Held {
                    reason: PURGED.to_owned(),
                };
                if mark != Some(&held) {
                    self.mark_session(&id, Some(&held)).await?;
                }
                left_out.insert(id, LeftOut::Unavailable(PURGED.to_owned()));
            }
        }
        Ok(left_out)
    }

    /// Say so before the restore, which then brings back what the main Store
    /// still has of the sessions that moved: all but their queues.
    pub fn runs_session_actors(&self) {
        self.moved
            .sessions
            .runs_actors
            .store(true, Ordering::Relaxed);
    }

    /// Whether this session is one of an actor that this Controller runs.
    #[must_use]
    pub fn is_run_by_actor(&self, left_out: &LeftOut) -> bool {
        let runs = self.moved.sessions.runs_actors.load(Ordering::Relaxed)
            && self.every_session_held().is_none();
        runs && matches!(left_out, LeftOut::Moved { .. })
    }

    /// The sessions that no longer belong to the Hub. If nobody has compared the
    /// marks with the ledger, these are all sessions with one.
    ///
    /// # Errors
    /// When the marks cannot be read.
    pub async fn left_out_sessions(&self) -> Result<BTreeMap<String, LeftOut>> {
        if let Some(settled) = &*self.moved.sessions.left_out.read() {
            return Ok(settled.clone());
        }
        let marks = self.session_marks().await?.into_keys();
        let reason = "its mark was not compared with the ledger";
        Ok(marks
            .map(|id| (id, LeftOut::Unavailable(reason.to_owned())))
            .collect())
    }
}

type Unmatched = BTreeMap<String, Option<String>>;

/// A restored Main may still have a mark but no corresponding session.
pub(crate) fn orphan_marks(db: &Connection) -> Result<Unmatched> {
    let mut statement = db.prepare(
        "SELECT substr(key,length(?1)+1),value FROM settings
         WHERE substr(key,1,length(?1))=?1 AND NOT EXISTS(
           SELECT 1 FROM sessions WHERE id=substr(settings.key,length(?1)+1))",
    )?;
    let rows = statement.query_map([MARK], |r| Ok((r.get(0)?, r.get(1)?)))?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

/// Last read of Main before closure. Start from the sessions themselves:
/// a session still in the Hub need not have a mark or a ledger row.
pub(crate) fn closure_sessions(
    db: &Connection,
    owners: &BTreeMap<String, u64>,
) -> Result<(BTreeMap<String, u64>, Unmatched)> {
    let mut query = db.prepare(
        "SELECT s.id, m.value FROM sessions AS s
        LEFT JOIN settings AS m ON m.key=?1 || s.id",
    )?;
    let mut rows = query.query([MARK])?;
    let mut moved = BTreeMap::new();
    let mut remaining = BTreeMap::new();
    while let Some(row) = rows.next()? {
        let id: String = row.get(0)?;
        let text: Option<String> = row.get(1)?;
        match text.as_deref().and_then(|s| serde_json::from_str(s).ok()) {
            Some(Mark::Moved { generation })
                if !id.is_empty() && generation > 0 && owners.get(&id) == Some(&generation) =>
            {
                ensure!(moved.insert(id, generation).is_none(), "duplicate session");
            }
            _ => {
                remaining.insert(id, text);
            }
        }
    }
    Ok((moved, remaining))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_and_the_ledger_agree_or_the_session_is_held() {
        let moving = Mark::Moving { generation: 2 };
        let moved = Mark::Moved { generation: 2 };
        let outcome = |mark: Option<&Mark>, owner| {
            let verdict = compare(mark, owner);
            let left = match verdict.left_out {
                None => "hub",
                Some(LeftOut::Moved { generation: 2 }) => "actor",
                Some(LeftOut::Moved { .. }) => "wrong",
                Some(LeftOut::Unavailable(_)) => "unavailable",
            };
            (left, verdict.change)
        };
        for owner in [None, Some(Owner::Hub)] {
            assert_eq!(outcome(None, owner), ("hub", Change::Nothing));
            assert_eq!(outcome(Some(&moving), owner), ("hub", Change::Remove));
            assert_eq!(
                outcome(Some(&moved), owner),
                ("unavailable", Change::Nothing)
            );
        }
        let same = Some(Owner::Actor(2));
        assert_eq!(
            outcome(Some(&moving), same),
            ("actor", Change::Write(moved.clone()))
        );
        assert_eq!(outcome(Some(&moved), same), ("actor", Change::Nothing));
        for mark in [&moving, &moved] {
            let other = Some(Owner::Actor(1));
            assert_eq!(outcome(Some(mark), other), ("unavailable", Change::Nothing));
        }
        let (left, change) = outcome(None, same);
        assert_eq!(left, "unavailable");
        let Change::Write(held @ Mark::Held { .. }) = change else {
            panic!("an actor without a mark gets one: {change:?}");
        };
        for owner in [None, Some(Owner::Hub), same] {
            assert_eq!(
                outcome(Some(&held), owner),
                ("unavailable", Change::Nothing)
            );
        }
    }

    #[tokio::test]
    async fn a_purge_keeps_a_deleted_session_with_a_mark() {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::connect("sqlite::memory:", dir.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        for id in ["marked", "plain"] {
            let session = crate::store::fixtures::session(id);
            store.insert_session(&session).await.unwrap();
            store.delete_session(id).await.unwrap();
        }
        let expired = sql::query("UPDATE sessions SET purge_after_at_ms=0");
        let db = store.marks_in().unwrap();
        expired.execute(&db.pool).await.unwrap();
        let moved = Mark::Moved { generation: 1 };
        store.mark_session("marked", Some(&moved)).await.unwrap();
        assert_eq!(store.purge_deleted(0).await.unwrap(), 1);
        store.mark_session("marked", None).await.unwrap();
        assert_eq!(store.purge_deleted(0).await.unwrap(), 1);
    }
}
