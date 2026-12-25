//! The watches that the actor `notices:<session>` keeps: "tell me when the turn
//! of my message to another session ends". The sender is the session that waits.
//!
//! Those of the main Store move with the notices, each as it is.
use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{Row, params};
use serde::{Deserialize, Serialize};
use sha2::{Digest as _, Sha256};

use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    agent_model::PEER_NOTICE_PREFIX,
    ledger_format,
    store::{
        StorageBackend, Store,
        agent_api_operations::peer_watches::PeerWatch,
        ledger_place::{Back, Domain, Place, Table},
    },
};

/// In the whole Home, as long as a result was not handed over yet.
pub const MOST: usize = 256;

pub struct WatchTables;

impl CoreTables for WatchTables {
    const NAME: &'static str = "watches";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_watches_rows(
            sender TEXT NOT NULL,
            target TEXT NOT NULL,
            -- The message ID of the prompt in the target.
            prompt TEXT NOT NULL,
            owner TEXT,
            kind TEXT NOT NULL,
            started_at_ms INTEGER NOT NULL,
            -- When the sessions were created, so that no other takes their ID.
            sender_born_ms INTEGER,
            target_born_ms INTEGER,
            -- The lease of both sessions. It stays the same when the watch moves
            -- to another sender.
            work TEXT NOT NULL,
            -- Its result was offered to the call that still waits.
            offered INTEGER NOT NULL,
            result TEXT,
            settled_at_ms INTEGER,
            reminders TEXT NOT NULL,
            PRIMARY KEY(sender, target, prompt),
            CHECK((result IS NULL)=(settled_at_ms IS NULL))
        ) STRICT;
        CREATE TABLE core_watches_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

type Tx<'a> = CoreTx<'a, WatchTables>;

/// What was said about a target that shows no activity.
#[derive(Clone, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Reminders {
    /// Also numbers their message IDs.
    pub sent: usize,
    /// One for each watch.
    pub idle: bool,
    /// Notices that are wrong once the target shows activity.
    pub standing: Vec<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Watch {
    pub target: String,
    pub prompt: String,
    pub owner: Option<String>,
    pub kind: String,
    pub started_at_ms: i64,
    pub sender_born_ms: Option<i64>,
    pub target_born_ms: Option<i64>,
    pub work: String,
    pub offered: bool,
    /// The text for the sender, and since when it waits for others.
    pub result: Option<(String, i64)>,
    pub reminders: Reminders,
}

impl Watch {
    /// Its sender still waits for the turn to end.
    #[must_use]
    pub const fn is_open(&self) -> bool {
        self.result.is_none() && !self.offered
    }
}

/// What is said about a watch to the actor of the session that waits. `target` and
/// `prompt` name one of its watches.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(tag = "watch", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Both sessions hold a lease for `work`, and keep it after this. Every request has
    /// one of its own: a lease that has ended never opens again.
    Begin {
        target: String,
        prompt: String,
        work: String,
        owner: Option<String>,
        kind: String,
        sender_born_ms: Option<i64>,
        target_born_ms: Option<i64>,
        /// Of the conversation of this session.
        clear_generation: u64,
    },
    /// The call that is still waiting gets the result.
    Offer { target: String, prompt: String },
    /// The turn has ended, and this is what to say.
    Settle {
        target: String,
        prompt: String,
        text: String,
        may_wait: bool,
    },
    /// There is nothing to say.
    Drop { target: String, prompt: String },
    /// The target shows no activity. Without a text, somebody else was told.
    Remind {
        target: String,
        prompt: String,
        text: Option<String>,
    },
    /// It shows activity again.
    Active { target: String, prompt: String },
    /// The user wrote to this session, or another target needs the user: no
    /// result waits any longer.
    Flush,
    /// Matrix has restarted. Nobody waits for the others any more, and each watch
    /// ends a day after it began, wherever its row comes from.
    Resume,
    /// Another session took over the work of this one.
    Move {
        target: String,
        prompt: String,
        to: String,
        /// When that session was created.
        born_ms: i64,
    },
}

fn watch(row: &Row<'_>) -> rusqlite::Result<Watch> {
    let reminders: String = row.get(11)?;
    Ok(Watch {
        target: row.get(0)?,
        prompt: row.get(1)?,
        owner: row.get(2)?,
        kind: row.get(3)?,
        started_at_ms: row.get(4)?,
        sender_born_ms: row.get(5)?,
        target_born_ms: row.get(6)?,
        work: row.get(7)?,
        offered: row.get(8)?,
        result: row.get::<_, Option<String>>(9)?.zip(row.get(10)?),
        reminders: serde_json::from_str(&reminders).map_err(|error| {
            rusqlite::Error::FromSqlConversionFailure(11, rusqlite::types::Type::Text, error.into())
        })?,
    })
}

/// The watches of a sender, by target and prompt.
///
/// # Errors
/// When the ledger cannot be read.
pub fn of(db: &Connection, sender: &str) -> Result<Vec<Watch>> {
    let mut query = db.prepare(
        "SELECT target,prompt,owner,kind,started_at_ms,sender_born_ms,target_born_ms,work,
             offered,result,settled_at_ms,reminders
         FROM core_watches_rows WHERE sender=? ORDER BY target,prompt",
    )?;
    let all = query.query_map([sender], watch)?;
    Ok(all.collect::<Result<_, _>>()?)
}

/// How many there are, of all senders.
///
/// # Errors
/// When the ledger cannot be read.
pub fn count(db: &Connection) -> Result<usize> {
    let count: i64 = db.query_row("SELECT count(*) FROM core_watches_rows", [], |r| r.get(0))?;
    Ok(usize::try_from(count)?)
}

/// Add a watch, or replace it.
///
/// # Errors
/// When it cannot be stored.
pub fn put(tx: &Tx<'_>, sender: &str, watch: &Watch) -> Result<()> {
    let (result, settled_at_ms) = watch.result.clone().unzip();
    tx.execute(
        "INSERT OR REPLACE INTO core_watches_rows VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?)",
        params![
            sender,
            watch.target,
            watch.prompt,
            watch.owner,
            watch.kind,
            watch.started_at_ms,
            watch.sender_born_ms,
            watch.target_born_ms,
            watch.work,
            watch.offered,
            result,
            settled_at_ms,
            serde_json::to_string(&watch.reminders)?
        ],
    )?;
    Ok(())
}

/// Refuse the commit that would begin one too many. Only for a new watch: one
/// that moves between sessions is in no table for a while, and must arrive.
///
/// # Errors
/// When there are more than [`MOST`].
pub fn within_limit(tx: &Tx<'_>) -> Result<()> {
    ensure!(count(tx)? <= MOST, "too many watches");
    Ok(())
}

/// # Errors
/// When it cannot be deleted.
pub fn remove(tx: &Tx<'_>, sender: &str, target: &str, prompt: &str) -> Result<()> {
    tx.execute(
        "DELETE FROM core_watches_rows WHERE sender=? AND target=? AND prompt=?",
        [sender, target, prompt],
    )?;
    Ok(())
}

/// The ID of the lease that both sessions of a watch hold.
#[must_use]
pub fn work_id(sender: &str, target: &str, prompt: &str) -> String {
    let key = serde_json::to_vec(&(sender, target, prompt)).expect("watch keys serialize");
    format!("{:x}", Sha256::digest(key))
}

/// The generation of a watch in the ledger, which no Controller has.
const HOME: &str = "home";

/// The words that the main Store has for an open watch.
fn as_it_was(sender: String, watch: Watch) -> PeerWatch {
    let Reminders { sent, idle, .. } = watch.reminders;
    let given = (sent > 0 || idle).then(|| {
        serde_json::json!({
            "cmid": format!("{PEER_NOTICE_PREFIX}{}:{}:r{sent}", watch.target, watch.prompt),
            "kind": "idle",
            "ids": [],
        })
    });
    PeerWatch {
        sender,
        target: watch.target,
        prompt: watch.prompt,
        owner: watch.owner,
        kind: watch.kind,
        started_at_ms: watch.started_at_ms,
        generation: HOME.into(),
        sender_created_at_ms: watch.sender_born_ms,
        target_created_at_ms: watch.target_born_ms,
        terminal: None,
        reminders: serde_json::Value::from_iter(given).to_string(),
    }
}

/// Those whose turn may still run, the oldest first.
pub(in crate::store) fn open(db: &Connection) -> Result<Vec<PeerWatch>> {
    let all = WatchTables::read(db)?.into_iter();
    let mut open: Vec<_> = all
        .filter(|(_, watch)| watch.result.is_none())
        .map(|(sender, watch)| as_it_was(sender, watch))
        .collect();
    open.sort_by_key(|watch| watch.started_at_ms);
    Ok(open)
}

/// Whether nobody was told yet how the turn ended.
pub(in crate::store) fn exists(
    db: &Connection,
    [sender, target, prompt]: [&str; 3],
) -> Result<bool> {
    let sql = "SELECT EXISTS(SELECT 1 FROM core_watches_rows \
         WHERE sender=? AND target=? AND prompt=?)";
    Ok(db.query_row(sql, [sender, target, prompt], |row| row.get(0))?)
}

impl Store {
    /// Whether the actors have the watches.
    ///
    /// # Errors
    /// When they are lost or cannot be read.
    pub async fn watches_have_moved(&self) -> Result<bool> {
        Ok(self.stay::<WatchTables>().await?.home().is_some())
    }

    /// Say something about a watch in the ledger. Saying it again changes nothing.
    ///
    /// # Errors
    /// When its actor cannot be reached. Then nobody knows whether it was heard.
    pub async fn say_to_watch(&self, sender: &str, command: Command) -> Result<()> {
        ensure!(self.watches_have_moved().await?, "the main Store has it");
        self.notice_commands()?.watch(sender, command).await
    }

    /// After a start: no result waits for another any longer.
    ///
    /// # Errors
    /// When an actor cannot be reached. All may be told again.
    pub async fn resume_moved_watches(&self) -> Result<()> {
        let stay = self.stay::<WatchTables>().await?;
        let Some(home) = stay.home() else {
            return Ok(());
        };
        let all = home.read::<WatchTables, _>(WatchTables::read).await?;
        drop(stay);
        let mut senders: Vec<_> = all.into_iter().map(|(sender, _)| sender).collect();
        senders.dedup();
        for sender in senders {
            self.say_to_watch(&sender, Command::Resume).await?;
        }
        Ok(())
    }
}

/// How a watch of the main Store ended (`peer_notices/recovery.rs`). Only what the
/// ledger has a place for can move.
#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum Ended {
    Discard,
    Notice {
        key: String,
        text: String,
        // What a call that waits is told. Nobody waits any more.
        #[serde(default, rename = "outcome")]
        _outcome: Option<String>,
        #[serde(default, rename = "detail")]
        _detail: Option<String>,
        #[serde(default)]
        startup_failure_seq: Option<u64>,
        #[serde(default)]
        batch_cmid: Option<String>,
        #[serde(default)]
        batch_members: Vec<serde_json::Value>,
    },
}

/// A reminder that was given.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Given {
    cmid: String,
    kind: String,
    ids: Vec<String>,
}

/// The same watch for the ledger. What the last Controller had only in memory is
/// gone, as it is today: who waits for a result, and which reminders wait.
fn as_it_is(old: PeerWatch) -> Result<(String, Watch)> {
    let key = format!("{}:{}", old.target, old.prompt);
    let result = match &old.terminal {
        None => None,
        Some(ended) => match serde_json::from_str(ended)? {
            Ended::Discard => bail!("it has ended"),
            Ended::Notice {
                startup_failure_seq: Some(_),
                ..
            } => bail!("a failed start waits for its cleanup"),
            Ended::Notice {
                key: other,
                batch_cmid,
                batch_members,
                ..
            } if other != key || batch_cmid.is_some() || !batch_members.is_empty() => {
                bail!("its notice has another ID")
            }
            // A start does not wait any longer for the others, so it does not
            // matter since when this one waits.
            Ended::Notice { text, .. } => Some((text, old.started_at_ms)),
        },
    };
    let given: Vec<Given> = serde_json::from_str(&old.reminders)?;
    let mut reminders = Reminders::default();
    for one in given {
        ensure!(
            one.kind == "idle" && one.ids.is_empty(),
            "a reminder of another kind"
        );
        let number = one
            .cmid
            .strip_prefix(&format!("{PEER_NOTICE_PREFIX}{key}:r"));
        let number = number.and_then(|number| number.parse().ok());
        let number: usize = number.context("a reminder with another ID")?;
        reminders.sent = reminders.sent.max(number);
        reminders.idle = true;
    }
    let watch = Watch {
        work: work_id(&old.sender, &old.target, &old.prompt),
        target: old.target,
        prompt: old.prompt,
        owner: old.owner,
        kind: old.kind,
        started_at_ms: old.started_at_ms,
        sender_born_ms: old.sender_created_at_ms,
        target_born_ms: old.target_created_at_ms,
        offered: false,
        result,
        reminders,
    };
    Ok((old.sender, watch))
}

impl Domain for WatchTables {
    const FORMAT: u32 = ledger_format::WORK;
    /// Each with the session that waits.
    type Rows = Vec<(String, Watch)>;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.watches
    }

    async fn read_main(store: &Store) -> Result<Self::Rows> {
        ensure!(
            matches!(store.backend, StorageBackend::Sqlite(_)),
            "only the watches of a SQLite Store move"
        );
        let mut all = Vec::new();
        for old in store.peer_watches().await? {
            let name = format!("the watch of {} on {}", old.sender, old.target);
            all.push(as_it_is(old).with_context(|| format!("{name} cannot move"))?);
        }
        let key = |(sender, watch): &(String, Watch)| {
            (sender.clone(), watch.target.clone(), watch.prompt.clone())
        };
        all.sort_by_key(key);
        // Two Controllers in a row can have left the same one.
        ensure!(
            all.windows(2).all(|two| key(&two[0]) != key(&two[1])),
            "two watches of the same prompt cannot move"
        );
        Ok(all)
    }

    fn read(db: &Connection) -> Result<Self::Rows> {
        let mut query =
            db.prepare("SELECT DISTINCT sender FROM core_watches_rows ORDER BY sender")?;
        let senders = query.query_map([], |row| row.get(0))?;
        let mut all = Vec::new();
        for sender in senders {
            let sender: String = sender?;
            let watches = of(db, &sender)?.into_iter();
            all.extend(watches.map(|watch| (sender.clone(), watch)));
        }
        Ok(all)
    }

    fn write(tx: &Tx<'_>, rows: &Self::Rows, at_ms: i64) -> Result<()> {
        for (sender, watch) in rows {
            put(tx, sender, watch)?;
        }
        tx.execute("INSERT INTO core_watches_moved VALUES(1,?)", [at_ms])?;
        Ok(())
    }
}

impl Back for WatchTables {
    const TABLES: &'static [&'static str] = &["core_watches_rows", "core_watches_moved"];

    /// A row is there only until its result was handed over, so there is none.
    fn for_main(db: &Connection) -> Result<Self::Rows> {
        ensure!(count(db)? == 0, "a watch is not over");
        Ok(Vec::new())
    }

    fn tables(_: &Self::Rows) -> Result<Vec<Table>> {
        Ok(vec![Table {
            name: "peer_watches",
            key: &["sender", "target", "prompt", "generation"],
            kept: &[],
            rows: Vec::new(),
        }])
    }
}

#[cfg(test)]
#[path = "watch_tests.rs"]
mod tests;
