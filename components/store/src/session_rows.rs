//! Rows of the `session` actors in the Home ledger. Only such an actor writes
//! them, in the commit of its own turn. No session has any yet.
use std::collections::BTreeSet;

use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension as _, params};

use crate::actor_ledger::{Connection, CoreTables, CoreTx, LocalCas, ObjectRef};

mod gate;
pub mod history;
mod purge;
pub use gate::Gate;
pub(crate) use purge::{disown, forget};

/// A larger text is an Object, so the ledger file stays small.
const LARGE: usize = 4 * 1024;

pub struct SessionTables;

impl CoreTables for SessionTables {
    const NAME: &'static str = "session";
    const STEPS: &'static [&'static str] = &[
        "
        -- Who decides about a session. No row means the Hub.
        CREATE TABLE core_session_owners(
            session_id TEXT PRIMARY KEY,
            owner TEXT NOT NULL CHECK(owner IN ('hub','actor')),
            -- Counts the moves to the actor.
            generation INTEGER NOT NULL
        ) STRICT;
        -- Text and attachments of a queued prompt, a draft or a prompt on its
        -- way, as JSON. The actor's state has the order and everything else.
        CREATE TABLE core_session_items(
            session_id TEXT NOT NULL,
            item_id TEXT NOT NULL,
            body TEXT,
            object TEXT,
            PRIMARY KEY(session_id, item_id),
            CHECK((body IS NULL) <> (object IS NULL))
        ) STRICT;
        -- Every prompt that was given to the worker, or may have been.
        CREATE TABLE core_session_prompts(
            session_id TEXT NOT NULL,
            generation INTEGER NOT NULL,
            epoch INTEGER NOT NULL,
            item_id TEXT NOT NULL,
            cmid TEXT,
            -- Author and sender, as JSON.
            origin TEXT NOT NULL,
            sender TEXT NOT NULL,
            effect_id TEXT NOT NULL UNIQUE,
            stage TEXT NOT NULL CHECK(stage IN
                ('leaving','delivered','unconfirmed','returned','parked','ended')),
            turn TEXT,
            left_at_ms INTEGER NOT NULL,
            changed_at_ms INTEGER NOT NULL,
            PRIMARY KEY(session_id, generation, epoch)
        ) STRICT;
        CREATE INDEX core_session_prompts_cmid
            ON core_session_prompts(session_id, cmid) WHERE cmid IS NOT NULL;
        -- IDs that clients made, for as long as the session exists. The ledger
        -- itself forgets an operation after 30 days.
        CREATE TABLE core_session_commands(
            session_id TEXT NOT NULL,
            kind TEXT NOT NULL CHECK(kind IN ('message','request')),
            id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('done','waiting')),
            at_ms INTEGER NOT NULL,
            PRIMARY KEY(session_id, kind, id)
        ) STRICT;
    ",
        "
        -- What the session answered to each move of a draft from or to the Trash,
        -- as JSON, for as long as the session exists.
        CREATE TABLE core_session_transfers(
            session_id TEXT NOT NULL,
            transfer_id TEXT NOT NULL,
            record TEXT NOT NULL,
            ended INTEGER NOT NULL CHECK(ended IN (0,1)),
            PRIMARY KEY(session_id, transfer_id)
        ) STRICT;
        CREATE INDEX core_session_transfers_open
            ON core_session_transfers(session_id) WHERE ended=0;
    ",
        "
        -- What works for the session, for as long as the session exists. The
        -- actor's state has the open ones too.
        CREATE TABLE core_session_leases(
            session_id TEXT NOT NULL,
            kind TEXT NOT NULL,
            work_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('granted','kept','cleanup','ended')),
            changed_at_ms INTEGER NOT NULL,
            PRIMARY KEY(session_id, kind, work_id)
        ) STRICT;
    ",
        "
        -- What the session knows of each notice that it was to tell its agent,
        -- and of the one prompt of each call to it, by message ID, for as long
        -- as the session exists. The actor's state has those that
        -- may still change.
        CREATE TABLE core_session_notices(
            session_id TEXT NOT NULL,
            notice_id TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN
                ('waiting','sending','sent','over','unconfirmed','dropped','withdrawn')),
            revision INTEGER NOT NULL,
            -- Somebody took it back.
            untold INTEGER NOT NULL CHECK(untold IN (0,1)),
            -- Its actor hears by message what becomes of it.
            reports INTEGER NOT NULL CHECK(reports IN (0,1)),
            clear_generation INTEGER NOT NULL,
            -- Of the prompt of a call: the first row of the transcript that can
            -- belong to its turn.
            from_seq INTEGER,
            changed_at_ms INTEGER NOT NULL,
            PRIMARY KEY(session_id, notice_id)
        ) STRICT;
    ",
        "CREATE INDEX core_session_requests_by_id
         ON core_session_commands(id, session_id) WHERE kind='request';",
    ];
}

pub type Tx<'a> = CoreTx<'a, SessionTables>;

/// How far a prompt came.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    Leaving,
    Delivered,
    Unconfirmed,
    /// It certainly did not arrive.
    Returned,
    /// It was unconfirmed and is a draft now.
    Parked,
    Ended,
}

impl Stage {
    const fn code(self) -> &'static str {
        match self {
            Self::Leaving => "leaving",
            Self::Delivered => "delivered",
            Self::Unconfirmed => "unconfirmed",
            Self::Returned => "returned",
            Self::Parked => "parked",
            Self::Ended => "ended",
        }
    }
}

/// The generation of a session that the actor owns.
///
/// # Errors
/// When the ledger cannot be read.
pub fn generation(db: &Connection, session: &str) -> Result<Option<u64>> {
    Ok(db
        .query_row(
            "SELECT generation FROM core_session_owners WHERE session_id=? AND owner='actor'",
            [session],
            |row| row.get(0),
        )
        .optional()?)
}

/// All sessions that the actor owns, and whether each has an item. One without
/// has an empty queue, because an item and its place there are one commit.
///
/// # Errors
/// When the ledger cannot be read.
pub fn owned(db: &Connection) -> Result<Vec<(String, bool)>> {
    let mut query = db.prepare(
        "SELECT session_id, EXISTS(
             SELECT 1 FROM core_session_items AS item WHERE item.session_id=owner.session_id)
         FROM core_session_owners AS owner WHERE owner='actor'",
    )?;
    let ids = query.query_map([], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// Every session that was with an actor at some time.
///
/// # Errors
/// When the rows cannot be read.
pub fn ever_owned(db: &Connection) -> Result<BTreeSet<String>> {
    let mut query = db.prepare("SELECT session_id FROM core_session_owners")?;
    let ids = query.query_map([], |row| row.get(0))?;
    Ok(ids.collect::<rusqlite::Result<_>>()?)
}

/// The actor owns the session from this commit on.
///
/// # Errors
/// When the actor owns it already.
pub fn take(tx: &Tx<'_>, session: &str) -> Result<()> {
    let changed = tx.execute(
        "INSERT INTO core_session_owners VALUES(?,'actor',1)
         ON CONFLICT(session_id) DO UPDATE SET owner='actor', generation=generation+1
         WHERE owner='hub'",
        [session],
    )?;
    ensure!(changed == 1, "the actor owns this session already");
    Ok(())
}

/// The Hub owns the session from this commit on. What the actor's rows say of
/// it stays.
///
/// # Errors
/// When the actor does not own it.
pub fn give_back(tx: &Tx<'_>, session: &str) -> Result<()> {
    let changed = tx.execute(
        "UPDATE core_session_owners SET owner='hub' WHERE session_id=? AND owner='actor'",
        [session],
    )?;
    ensure!(changed == 1, "no actor owns this session");
    Ok(())
}

/// The text of an item, ready for a commit.
pub enum Body {
    Inline(String),
    Object(ObjectRef),
}

impl Body {
    /// Publish a large text. It syncs files, so it runs before the commit. An
    /// Object that no commit refers to is collected later.
    ///
    /// # Errors
    /// When the Object cannot be written.
    pub fn stage(cas: &LocalCas, json: String) -> Result<Self> {
        Ok(if json.len() > LARGE {
            Self::Object(cas.stage(json.as_bytes())?)
        } else {
            Self::Inline(json)
        })
    }
}

fn holder(session: &str, item: &str) -> String {
    format!("item/{}/{session}/{item}", session.len())
}

/// Store or replace the text of an item.
///
/// # Errors
/// When the row or the reference to its Object cannot be written.
pub fn put_item(tx: &Tx<'_>, session: &str, item: &str, body: Body) -> Result<()> {
    let (inline, object) = match &body {
        Body::Inline(json) => (Some(json.as_str()), None),
        Body::Object(object) => (None, Some(object.digest())),
    };
    tx.execute(
        "INSERT INTO core_session_items VALUES(?,?,?,?)
         ON CONFLICT(session_id, item_id)
         DO UPDATE SET body=excluded.body, object=excluded.object",
        params![session, item, inline, object],
    )?;
    let holder = holder(session, item);
    tx.release(&holder)?;
    if let Body::Object(object) = body {
        tx.hold(&holder, object)?;
    }
    Ok(())
}

/// # Errors
/// When the item has no text.
pub fn drop_item(tx: &Tx<'_>, session: &str, item: &str) -> Result<()> {
    let dropped = tx.execute(
        "DELETE FROM core_session_items WHERE session_id=? AND item_id=?",
        [session, item],
    )?;
    ensure!(dropped == 1, "the item has no text");
    tx.release(&holder(session, item))
}

/// The text of an item, as it was given to [`Body::stage`].
///
/// # Errors
/// When the ledger or the Object cannot be read.
pub fn item(db: &Connection, cas: &LocalCas, session: &str, item: &str) -> Result<Option<String>> {
    let row: Option<(Option<String>, Option<String>)> = db
        .query_row(
            "SELECT body, object FROM core_session_items WHERE session_id=? AND item_id=?",
            [session, item],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
        .optional()?;
    row.map(|(inline, object)| match inline {
        Some(json) => Ok(json),
        None => Ok(String::from_utf8(
            cas.read(&object.context("an item without a text")?)?,
        )?),
    })
    .transpose()
}

/// The IDs of all items that have a text, sorted.
///
/// # Errors
/// When the ledger cannot be read.
pub fn item_ids(db: &Connection, session: &str) -> Result<Vec<String>> {
    let mut query =
        db.prepare("SELECT item_id FROM core_session_items WHERE session_id=? ORDER BY item_id")?;
    let ids = query.query_map([session], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// Names one prompt for ever.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct PromptKey<'a> {
    pub session: &'a str,
    pub generation: u64,
    pub epoch: u64,
}

pub struct NewPrompt<'a> {
    pub item: &'a str,
    pub cmid: Option<&'a str>,
    /// JSON.
    pub origin: &'a str,
    /// JSON.
    pub sender: &'a str,
    pub effect_id: &'a str,
}

/// Record a prompt in the commit that proposes its effect.
///
/// # Errors
/// When this prompt was recorded before.
pub fn prompt_leaves(
    tx: &Tx<'_>,
    key: PromptKey<'_>,
    prompt: &NewPrompt<'_>,
    at_ms: i64,
) -> Result<()> {
    tx.execute(
        "INSERT INTO core_session_prompts VALUES(?1,?2,?3,?4,?5,?6,?7,?8,'leaving',NULL,?9,?9)",
        params![
            key.session,
            key.generation,
            key.epoch,
            prompt.item,
            prompt.cmid,
            prompt.origin,
            prompt.sender,
            prompt.effect_id,
            at_ms
        ],
    )?;
    Ok(())
}

/// # Errors
/// When there is no such prompt.
pub fn set_prompt(
    tx: &Tx<'_>,
    key: PromptKey<'_>,
    stage: Stage,
    turn: Option<&str>,
    at_ms: i64,
) -> Result<()> {
    let changed = tx.execute(
        "UPDATE core_session_prompts
         SET stage=?4, turn=coalesce(?5,turn), changed_at_ms=?6
         WHERE session_id=?1 AND generation=?2 AND epoch=?3",
        params![
            key.session,
            key.generation,
            key.epoch,
            stage.code(),
            turn,
            at_ms
        ],
    )?;
    ensure!(changed == 1, "unknown prompt");
    Ok(())
}

/// Whether the turn of this prompt ended, so that its text is gone.
///
/// # Errors
/// When the ledger cannot be read.
pub fn ended(db: &Connection, key: PromptKey<'_>) -> Result<bool> {
    is_at(db, key, Stage::Ended)
}

/// Whether the prompt has still to leave, as far as the actor knows.
///
/// # Errors
/// When the ledger cannot be read.
pub fn leaves(db: &Connection, key: PromptKey<'_>) -> Result<bool> {
    is_at(db, key, Stage::Leaving)
}

/// Whether the actor knows that the agent has the prompt.
///
/// # Errors
/// When the ledger cannot be read.
pub fn arrived(db: &Connection, key: PromptKey<'_>) -> Result<bool> {
    is_at(db, key, Stage::Delivered)
}

fn is_at(db: &Connection, key: PromptKey<'_>, at: Stage) -> Result<bool> {
    let stage: Option<String> = db
        .query_row(
            "SELECT stage FROM core_session_prompts
             WHERE session_id=? AND generation=? AND epoch=?",
            params![key.session, key.generation, key.epoch],
            |row| row.get(0),
        )
        .optional()?;
    Ok(stage.as_deref() == Some(at.code()))
}

/// A prompt of this session that the actor has decided to send.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Decided {
    pub at_ms: i64,
    /// Another attempt under the same message ID left, or may have.
    pub used: bool,
}

/// None when there is no such prompt.
///
/// # Errors
/// When the ledger cannot be read.
pub fn decided(db: &Connection, key: PromptKey<'_>) -> Result<Option<Decided>> {
    Ok(db
        .query_row(
            "SELECT left_at_ms, EXISTS(SELECT 1 FROM core_session_prompts other
                 WHERE other.session_id=this.session_id AND other.cmid=this.cmid
                 AND (other.generation<>this.generation OR other.epoch<>this.epoch)
                 AND other.stage NOT IN ('returned','parked'))
             FROM core_session_prompts this
             WHERE session_id=? AND generation=? AND epoch=?",
            params![key.session, key.generation, key.epoch],
            |row| {
                Ok(Decided {
                    at_ms: row.get(0)?,
                    used: row.get(1)?,
                })
            },
        )
        .optional()?)
}

/// The item that left as this prompt.
///
/// # Errors
/// When the ledger cannot be read.
pub fn item_of(db: &Connection, key: PromptKey<'_>) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT item_id FROM core_session_prompts
             WHERE session_id=? AND generation=? AND epoch=?",
            params![key.session, key.generation, key.epoch],
            |row| row.get(0),
        )
        .optional()?)
}

/// Which prompts count as a use of their message ID. One that returned never
/// does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Use {
    /// It arrived, or may have.
    Ever,
    /// It is on its way, runs, or nobody knows.
    Now,
}

/// Whether a prompt used this message ID.
///
/// # Errors
/// When the ledger cannot be read.
pub fn used(db: &Connection, session: &str, cmid: &str, when: Use) -> Result<bool> {
    let over = match when {
        Use::Ever => "'returned'",
        Use::Now => "'returned','parked','ended'",
    };
    Ok(db.query_row(
        &format!(
            "SELECT EXISTS(SELECT 1 FROM core_session_prompts
             WHERE session_id=? AND cmid=? AND stage NOT IN ({over}))"
        ),
        [session, cmid],
        |row| row.get(0),
    )?)
}

/// Every message ID that a prompt of this session used.
///
/// # Errors
/// When the ledger cannot be read.
pub fn all_used(db: &Connection, session: &str) -> Result<Vec<String>> {
    let mut query = db.prepare(
        "SELECT DISTINCT cmid FROM core_session_prompts
         WHERE session_id=? AND cmid IS NOT NULL AND stage<>'returned'",
    )?;
    let ids = query.query_map([session], |row| row.get(0))?;
    Ok(ids.collect::<Result<_, _>>()?)
}

/// An ID that a client made.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ClientId<'a> {
    /// Of a message.
    Message(&'a str),
    /// Of any other command.
    Request(&'a str),
}

impl<'a> ClientId<'a> {
    const fn columns(self) -> (&'static str, &'a str) {
        match self {
            Self::Message(id) => ("message", id),
            Self::Request(id) => ("request", id),
        }
    }
}

/// None if the session never took this ID, otherwise whether its command still
/// waits.
///
/// # Errors
/// When the ledger cannot be read.
pub fn command(db: &Connection, session: &str, id: ClientId<'_>) -> Result<Option<bool>> {
    let (kind, id) = id.columns();
    Ok(db
        .query_row(
            "SELECT state='waiting' FROM core_session_commands
             WHERE session_id=? AND kind=? AND id=?",
            [session, kind, id],
            |row| row.get(0),
        )
        .optional()?)
}

/// Remember an ID, or change whether its command waits.
///
/// # Errors
/// When the row cannot be written.
pub fn set_command(
    tx: &Tx<'_>,
    session: &str,
    id: ClientId<'_>,
    waiting: bool,
    at_ms: i64,
) -> Result<()> {
    let (kind, id) = id.columns();
    let state = if waiting { "waiting" } else { "done" };
    tx.execute(
        "INSERT INTO core_session_commands VALUES(?,?,?,?,?)
         ON CONFLICT(session_id, kind, id) DO UPDATE SET state=excluded.state",
        params![session, kind, id, state, at_ms],
    )?;
    Ok(())
}

/// What the session remembers of this work: the state of its lease.
///
/// # Errors
/// When the ledger cannot be read.
pub fn lease(db: &Connection, session: &str, kind: &str, work: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT state FROM core_session_leases
             WHERE session_id=? AND kind=? AND work_id=?",
            [session, kind, work],
            |row| row.get(0),
        )
        .optional()?)
}

/// The leases of this kind that have not ended, as session, work and state.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open_leases(db: &Connection, kind: &str) -> Result<Vec<(String, String, String)>> {
    let mut rows = db.prepare_cached(
        "SELECT session_id, work_id, state FROM core_session_leases
         WHERE kind=? AND state<>'ended' ORDER BY changed_at_ms, session_id, work_id",
    )?;
    let rows = rows.query_map([kind], |row| Ok((row.get(0)?, row.get(1)?, row.get(2)?)))?;
    Ok(rows.collect::<Result<_, _>>()?)
}

/// # Errors
/// When the lease has ended already, or the row cannot be written.
pub fn set_lease(
    tx: &Tx<'_>,
    session: &str,
    (kind, work): (&str, &str),
    state: &str,
    at_ms: i64,
) -> Result<()> {
    let changed = tx.execute(
        "INSERT INTO core_session_leases VALUES(?,?,?,?,?)
         ON CONFLICT(session_id, kind, work_id)
         DO UPDATE SET state=excluded.state, changed_at_ms=excluded.changed_at_ms
         WHERE state<>'ended'",
        params![session, kind, work, state, at_ms],
    )?;
    ensure!(changed == 1, "the lease has ended");
    Ok(())
}

/// What the session knows of a notice.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Notice {
    pub state: String,
    pub revision: u64,
    pub untold: bool,
    pub reports: bool,
    pub clear_generation: u64,
    pub from_seq: Option<u64>,
}

/// # Errors
/// When the ledger cannot be read.
pub fn notice(db: &Connection, session: &str, notice: &str) -> Result<Option<Notice>> {
    Ok(db
        .query_row(
            "SELECT state, revision, untold, reports, clear_generation, from_seq
             FROM core_session_notices WHERE session_id=? AND notice_id=?",
            [session, notice],
            |row| {
                Ok(Notice {
                    state: row.get(0)?,
                    revision: row.get(1)?,
                    untold: row.get(2)?,
                    reports: row.get(3)?,
                    clear_generation: row.get(4)?,
                    from_seq: row.get(5)?,
                })
            },
        )
        .optional()?)
}

/// # Errors
/// When the row has a newer revision, or cannot be written.
pub fn set_notice(
    tx: &Tx<'_>,
    session: &str,
    notice: &str,
    row: &Notice,
    at_ms: i64,
) -> Result<()> {
    let changed = tx.execute(
        "INSERT INTO core_session_notices VALUES(?,?,?,?,?,?,?,?,?)
         ON CONFLICT(session_id, notice_id)
         DO UPDATE SET state=excluded.state, revision=excluded.revision,
             untold=excluded.untold, reports=excluded.reports,
             clear_generation=excluded.clear_generation,
             from_seq=excluded.from_seq, changed_at_ms=excluded.changed_at_ms
         WHERE revision<=excluded.revision",
        params![
            session,
            notice,
            row.state,
            row.revision,
            row.untold,
            row.reports,
            row.clear_generation,
            row.from_seq,
            at_ms
        ],
    )?;
    ensure!(changed == 1, "the notice has changed since");
    Ok(())
}

/// What the session remembers of a transfer.
///
/// # Errors
/// When the ledger cannot be read.
pub fn transfer(db: &Connection, session: &str, transfer: &str) -> Result<Option<String>> {
    Ok(db
        .query_row(
            "SELECT record FROM core_session_transfers WHERE session_id=? AND transfer_id=?",
            [session, transfer],
            |row| row.get(0),
        )
        .optional()?)
}

/// Remember a transfer, or that it ended.
///
/// # Errors
/// When it has ended already, or the row cannot be written.
pub fn set_transfer(
    tx: &Tx<'_>,
    session: &str,
    transfer: &str,
    record: &str,
    ended: bool,
) -> Result<()> {
    let changed = tx.execute(
        "INSERT INTO core_session_transfers VALUES(?,?,?,?)
         ON CONFLICT(session_id, transfer_id)
         DO UPDATE SET record=excluded.record, ended=excluded.ended WHERE ended=0",
        params![session, transfer, record, ended],
    )?;
    ensure!(changed == 1, "the transfer has ended");
    Ok(())
}

/// The transfers that have not ended, with their records. The session can be
/// neither purged nor moved while there is one.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open_transfers(db: &Connection, session: &str) -> Result<Vec<(String, String)>> {
    let mut query = db.prepare(
        "SELECT transfer_id, record FROM core_session_transfers
         WHERE session_id=? AND ended=0 ORDER BY transfer_id",
    )?;
    let open = query.query_map([session], |row| Ok((row.get(0)?, row.get(1)?)))?;
    Ok(open.collect::<Result<_, _>>()?)
}
