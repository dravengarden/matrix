//! Deliveries in the Home ledger: rows that a user's actor writes, in the
//! commit of its own turn. The occurrences stay in the main Store, where their
//! producers commit them; the actor takes each one when it is due.
use std::path::Path;

use anyhow::{Context as _, Result, ensure};
use rusqlite::params;
use serde::{Deserialize, Serialize};
use tokio::task::spawn_blocking;

use super::{Delivery, Intent};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger, WriteClass},
    ledger_format,
    store::{StorageBackend, Store, ledger_place::says, observed_sql as sql},
    task_notifications::Category,
};

pub struct NotificationTables;

impl CoreTables for NotificationTables {
    const NAME: &'static str = "notifications";
    const STEPS: &'static [&'static str] = &["
        -- An occurrence that was taken, with its audience frozen.
        CREATE TABLE core_notifications_intents(
            owner TEXT NOT NULL,
            dedupe_key TEXT NOT NULL,
            session TEXT NOT NULL,
            category TEXT NOT NULL,
            destination TEXT NOT NULL,
            marker TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            taken_at_ms INTEGER NOT NULL,
            PRIMARY KEY(owner, dedupe_key)
        ) STRICT;
        CREATE INDEX core_notifications_taken ON core_notifications_intents(taken_at_ms);
        -- `push` names the effect that is sending a pending delivery.
        CREATE TABLE core_notifications_deliveries(
            owner TEXT NOT NULL,
            dedupe_key TEXT NOT NULL,
            endpoint TEXT NOT NULL,
            state TEXT NOT NULL CHECK(state IN ('pending','sent','failed','dropped')),
            attempts INTEGER NOT NULL,
            next_attempt_at_ms INTEGER NOT NULL,
            push TEXT,
            PRIMARY KEY(owner, dedupe_key, endpoint)
        ) STRICT;
        CREATE INDEX core_notifications_due ON core_notifications_deliveries(next_attempt_at_ms)
            WHERE state='pending' AND push IS NULL;
        CREATE INDEX core_notifications_pushed ON core_notifications_deliveries(push)
            WHERE push IS NOT NULL;
        -- Present once this ledger, and not the main Store, has the deliveries.
        CREATE TABLE core_notifications_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            deliveries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// A command for one user's actor.
#[derive(Clone, Debug, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum Command {
    /// Deliver an occurrence to `endpoints`, and to nobody that enrolls later.
    /// Repeating it changes nothing.
    Take {
        dedupe_key: String,
        session: String,
        category: String,
        destination: String,
        marker: String,
        expires_at_ms: i64,
        endpoints: Vec<String>,
        at_ms: i64,
    },
    /// Send these pending deliveries to `endpoint` as one push.
    Push {
        endpoint: String,
        dedupe_keys: Vec<String>,
    },
}

impl Command {
    #[must_use]
    pub fn take(intent: Intent, endpoints: Vec<String>, at_ms: i64) -> Self {
        Self::Take {
            dedupe_key: intent.dedupe_key,
            session: intent.session_id,
            category: intent.category.code().into(),
            destination: intent.destination,
            marker: intent.marker,
            expires_at_ms: intent.expires_at_ms,
            endpoints,
            at_ms,
        }
    }
}

/// What one pass of a push made of a delivery.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Outcome {
    Sent,
    Failed,
    Dropped,
    /// Still pending. `attempts` is unchanged if nothing was sent.
    Again {
        attempts: i64,
        at_ms: i64,
    },
}

impl Outcome {
    /// The final state, `None` while it is pending.
    #[must_use]
    pub fn state(&self) -> Option<&'static str> {
        match self {
            Self::Sent => Some("sent"),
            Self::Failed => Some("failed"),
            Self::Dropped => Some("dropped"),
            Self::Again { .. } => None,
        }
    }
}

const COLUMNS: &str = "i.dedupe_key,i.owner,i.session,i.category,i.destination,i.marker,\
     i.expires_at_ms,d.endpoint,d.attempts FROM core_notifications_deliveries d \
     JOIN core_notifications_intents i USING(owner,dedupe_key)";

fn deliveries(
    db: &Connection,
    condition: &str,
    values: impl rusqlite::Params,
) -> Result<Vec<Delivery>> {
    let mut query = db.prepare(&format!("SELECT {COLUMNS} WHERE {condition}"))?;
    let rows = query
        .query_map(values, |row| {
            Ok((
                row.get::<_, String>(3)?,
                Delivery {
                    intent: Intent {
                        dedupe_key: row.get(0)?,
                        owner_user_id: row.get(1)?,
                        session_id: row.get(2)?,
                        category: Category::Input,
                        destination: row.get(4)?,
                        marker: row.get(5)?,
                        expires_at_ms: row.get(6)?,
                    },
                    endpoint_sha256: row.get(7)?,
                    attempts: row.get(8)?,
                },
            ))
        })?
        .collect::<Result<Vec<_>, _>>()?;
    rows.into_iter()
        .map(|(category, mut delivery)| {
            delivery.intent.category = Category::parse(&category).context("unknown category")?;
            Ok(delivery)
        })
        .collect()
}

/// Pending deliveries whose time has come and that no push has claimed.
///
/// # Errors
/// When the ledger cannot be read.
pub fn due(db: &Connection, now_ms: i64, limit: i64) -> Result<Vec<Delivery>> {
    deliveries(
        db,
        "d.state='pending' AND d.push IS NULL AND d.next_attempt_at_ms<=?1 \
         ORDER BY d.next_attempt_at_ms LIMIT ?2",
        params![now_ms, limit],
    )
}

/// The deliveries that `push` is sending. None once its outcome is stored.
///
/// # Errors
/// When the ledger cannot be read.
pub fn claimed(db: &Connection, push: &str) -> Result<Vec<Delivery>> {
    deliveries(db, "d.push=?1 ORDER BY i.dedupe_key", [push])
}

/// How many pushes have not reported yet. One whose report is parked keeps its
/// deliveries claimed, but it is not running.
///
/// # Errors
/// When the ledger cannot be read.
pub fn open_pushes(db: &Connection) -> Result<usize> {
    let open: i64 = db.query_row(
        "SELECT count(DISTINCT d.push) FROM core_notifications_deliveries d
         JOIN effects e ON e.effect_id=d.push
         LEFT JOIN effect_schedule s ON s.effect_id=d.push
         WHERE d.push IS NOT NULL AND coalesce(s.reported,0)=0",
        [],
        |row| row.get(0),
    )?;
    Ok(usize::try_from(open)?)
}

/// Whether this ledger has the deliveries.
///
/// # Errors
/// When the ledger cannot be read.
pub fn moved(db: &Connection) -> Result<bool> {
    Ok(db.query_row(
        "SELECT EXISTS(SELECT 1 FROM core_notifications_moved)",
        [],
        |row| row.get(0),
    )?)
}

/// Store a `Take`, once.
///
/// # Errors
/// When a row cannot be written.
pub fn take(tx: &CoreTx<'_, NotificationTables>, owner: &str, command: &Command) -> Result<()> {
    let Command::Take {
        dedupe_key,
        session,
        category,
        destination,
        marker,
        expires_at_ms,
        endpoints,
        at_ms,
    } = command
    else {
        anyhow::bail!("not an occurrence");
    };
    let new = tx.execute(
        "INSERT OR IGNORE INTO core_notifications_intents VALUES(?,?,?,?,?,?,?,?)",
        params![
            owner,
            dedupe_key,
            session,
            category,
            destination,
            marker,
            expires_at_ms,
            at_ms
        ],
    )?;
    if new == 0 {
        return Ok(());
    }
    for endpoint in endpoints {
        tx.execute(
            "INSERT INTO core_notifications_deliveries VALUES(?,?,?,'pending',0,?,NULL)",
            params![owner, dedupe_key, endpoint, at_ms],
        )?;
    }
    Ok(())
}

/// Reserve the deliveries of one push for `push`.
///
/// # Errors
/// When one is not pending, or another push has it.
pub fn claim(
    tx: &CoreTx<'_, NotificationTables>,
    owner: &str,
    endpoint: &str,
    dedupe_keys: &[String],
    push: &str,
) -> Result<()> {
    ensure!(!dedupe_keys.is_empty(), "an empty push");
    for key in dedupe_keys {
        let claimed = tx.execute(
            "UPDATE core_notifications_deliveries SET push=?
             WHERE owner=? AND dedupe_key=? AND endpoint=? AND state='pending' AND push IS NULL",
            [push, owner, key, endpoint],
        )?;
        ensure!(claimed == 1, "a delivery is no longer due");
    }
    Ok(())
}

/// Store what became of `push`. A delivery without an outcome stays pending.
///
/// # Errors
/// When a row cannot be written.
pub fn settle(
    tx: &CoreTx<'_, NotificationTables>,
    owner: &str,
    push: &str,
    outcomes: &[(String, Outcome)],
) -> Result<()> {
    for (key, outcome) in outcomes {
        let (attempts, at_ms) = match outcome {
            Outcome::Again { attempts, at_ms } => (Some(attempts), Some(at_ms)),
            _ => (None, None),
        };
        tx.execute(
            "UPDATE core_notifications_deliveries SET push=NULL,state=?1,
                attempts=coalesce(?2,attempts),next_attempt_at_ms=coalesce(?3,next_attempt_at_ms)
             WHERE owner=?4 AND dedupe_key=?5 AND push=?6",
            params![
                outcome.state().unwrap_or("pending"),
                attempts,
                at_ms,
                owner,
                key,
                push
            ],
        )?;
    }
    tx.execute(
        "UPDATE core_notifications_deliveries SET push=NULL WHERE owner=? AND push=?",
        [owner, push],
    )?;
    Ok(())
}

/// Forget occurrences taken before `before_ms`.
///
/// # Errors
/// When a row cannot be removed.
pub fn prune(tx: &CoreTx<'_, NotificationTables>, before_ms: i64) -> Result<()> {
    tx.execute(
        "DELETE FROM core_notifications_deliveries WHERE (owner,dedupe_key) IN
            (SELECT owner,dedupe_key FROM core_notifications_intents WHERE taken_at_ms<?)",
        [before_ms],
    )?;
    tx.execute(
        "DELETE FROM core_notifications_intents WHERE taken_at_ms<?",
        [before_ms],
    )?;
    Ok(())
}

/// When the oldest pending delivery was due, also one that a push has claimed.
///
/// # Errors
/// When the ledger cannot be read.
pub fn oldest_due(db: &Connection) -> Result<Option<i64>> {
    Ok(db.query_row(
        "SELECT min(next_attempt_at_ms) FROM core_notifications_deliveries WHERE state='pending'",
        [],
        |row| row.get(0),
    )?)
}

type Pending = (
    (String, String, String, String, String, String, i64, i64),
    (String, i64, i64),
);

/// A private key of the main Store beside the Hub's settings, as in
/// `creation_receipts`: the ledger may have the deliveries. Without the ledger
/// the rows left behind must not be sent.
const IN_USE: &str = "notification_ledger:in_use";

impl Store {
    /// Whether a ledger may have the deliveries. Ask it, if it is here.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn notifications_may_have_moved(&self) -> Result<bool> {
        const QUERY: &str = "SELECT EXISTS(SELECT 1 FROM settings WHERE key=$1)";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                let query = sql::query_scalar(QUERY).bind(IN_USE);
                query.fetch_one(&db.pool).await?
            }
            StorageBackend::Sqlite(db) => {
                let query = sql::query_scalar(QUERY).bind(IN_USE);
                query.fetch_one(&db.pool).await?
            }
        })
    }

    /// Whether a ledger had them. Then no other one can say that they did not move.
    async fn notifications_have_moved(&self) -> Result<bool> {
        const QUERY: &str =
            "SELECT EXISTS(SELECT 1 FROM settings WHERE key=$1 AND value='\"moved\"')";
        Ok(match &self.backend {
            StorageBackend::Postgres(db) => {
                let query = sql::query_scalar(QUERY).bind(IN_USE);
                query.fetch_one(&db.pool).await?
            }
            StorageBackend::Sqlite(db) => {
                let query = sql::query_scalar(QUERY).bind(IN_USE);
                query.fetch_one(&db.pool).await?
            }
        })
    }

    /// Whether this open ledger has the deliveries. Its tables are there afterwards,
    /// and the note says what was found.
    ///
    /// # Errors
    /// When this is not the ledger that they moved to, or may have moved to: then the
    /// rows here were perhaps sent, and must not be sent again. The ledger and the note
    /// stay as they are, so a later start finds the same.
    pub async fn notifications_are_in(&self, ledger: &Ledger) -> Result<bool> {
        let look = ledger.clone();
        let look = move || look.read(|db| says(db, "core_notifications_moved"));
        let found = spawn_blocking(look).await??;
        let missed = match found {
            Some(true) => false,
            // A move installs the tables before it writes its note.
            Some(false) => self.notifications_have_moved().await?,
            None => self.notifications_may_have_moved().await?,
        };
        ensure!(
            !missed,
            "the deliveries moved to a Home ledger that is not this one"
        );
        let tables = ledger.clone();
        spawn_blocking(move || tables.install_core::<NotificationTables>()).await??;
        let moved = found == Some(true);
        self.note_notifications_moved(moved).await?;
        Ok(moved)
    }

    /// Before the move: a ledger may soon have them.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn note_notifications_moving(&self) -> Result<()> {
        self.write_notifications_note(
            "INSERT INTO settings(key,value) VALUES($1,'true') ON CONFLICT(key) DO NOTHING",
        )
        .await
    }

    /// Note what the ledger says.
    ///
    /// # Errors
    /// When the main Store cannot be written.
    pub async fn note_notifications_moved(&self, moved: bool) -> Result<()> {
        self.write_notifications_note(if moved {
            "INSERT INTO settings(key,value) VALUES($1,'\"moved\"') \
             ON CONFLICT(key) DO UPDATE SET value=excluded.value"
        } else {
            "DELETE FROM settings WHERE key=$1"
        })
        .await
    }

    async fn write_notifications_note(&self, query: &'static str) -> Result<()> {
        match &self.backend {
            StorageBackend::Postgres(db) => {
                sql::query(query).bind(IN_USE).execute(&db.pool).await?;
            }
            StorageBackend::Sqlite(db) => {
                sql::query(query).bind(IN_USE).execute(&db.pool).await?;
            }
        }
        Ok(())
    }

    /// Move the pending deliveries into the ledger. Nobody may deliver
    /// meanwhile. The ledger commit decides; repeating the move changes
    /// nothing, and a failure leaves the deliveries where they were.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release puts that format in use
    /// and the host refuses older readers.
    pub async fn move_notifications(&self, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_notifications_as(ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which puts the format in use.
    ///
    /// # Errors
    /// Like `move_notifications`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_notifications_for_test(&self, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_notifications_as(ledger, floor, &[ledger_format::NOTIFICATIONS])
            .await
    }

    async fn move_notifications_as(
        &self,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        const FORMAT: u32 = ledger_format::NOTIFICATIONS;
        const PENDING: &str = "SELECT i.owner_user_id,i.dedupe_key,i.session_id,i.category,\
             i.destination,i.marker,i.expires_at_ms,COALESCE(i.expanded_at_ms,i.created_at_ms),\
             d.endpoint_sha256,d.attempts,d.next_attempt_at_ms FROM notification_deliveries d \
             JOIN notification_intents i ON i.dedupe_key=d.dedupe_key WHERE d.state='pending' \
             ORDER BY i.dedupe_key,d.endpoint_sha256";
        type Row = (
            String,
            String,
            String,
            String,
            String,
            String,
            i64,
            i64,
            String,
            i64,
            i64,
        );
        ensure!(
            writes.contains(&FORMAT) && ledger_format::reader_floor(floor) >= FORMAT,
            "rollback_release_unverified"
        );
        // Else rows that were perhaps sent would come into another ledger.
        if self.notifications_are_in(ledger).await? {
            return Ok(());
        }
        let rows: Vec<Row> = match &self.backend {
            StorageBackend::Postgres(db) => sql::query_as(PENDING).fetch_all(&db.pool).await?,
            StorageBackend::Sqlite(db) => sql::query_as(PENDING).fetch_all(&db.pool).await?,
        };
        let rows: Vec<Pending> = rows
            .into_iter()
            .map(|(a, b, c, d, e, f, g, h, i, j, k)| ((a, b, c, d, e, f, g, h), (i, j, k)))
            .collect();
        self.note_notifications_moving().await?;
        let (floor, now) = (floor.to_owned(), chrono::Utc::now().timestamp_millis());
        ledger
            .core::<NotificationTables, _>(WriteClass::Control, move |tx| {
                if moved(tx)? {
                    return Ok(());
                }
                import(tx, &rows, now)?;
                ledger_format::mark_as(tx, &floor, FORMAT, writes)
            })
            .await
    }
}

fn import(tx: &CoreTx<'_, NotificationTables>, rows: &[Pending], now_ms: i64) -> Result<()> {
    for (intent, (endpoint, attempts, next)) in rows {
        tx.execute(
            "INSERT OR IGNORE INTO core_notifications_intents VALUES(?,?,?,?,?,?,?,?)",
            params![
                intent.0, intent.1, intent.2, intent.3, intent.4, intent.5, intent.6, intent.7
            ],
        )?;
        tx.execute(
            "INSERT INTO core_notifications_deliveries VALUES(?,?,?,'pending',?,?,NULL)",
            params![intent.0, intent.1, endpoint, attempts, next],
        )?;
    }
    let (mut read, mut stored) = (rows.to_vec(), imported(tx)?);
    read.sort_unstable();
    stored.sort_unstable();
    ensure!(
        read == stored,
        "the ledger has other deliveries than were read"
    );
    tx.execute(
        "INSERT INTO core_notifications_moved VALUES(1,?,?)",
        params![i64::try_from(rows.len())?, now_ms],
    )?;
    Ok(())
}

fn imported(tx: &CoreTx<'_, NotificationTables>) -> Result<Vec<Pending>> {
    let mut query = tx.prepare(
        "SELECT owner,dedupe_key,session,category,destination,marker,expires_at_ms,taken_at_ms,
            endpoint,attempts,next_attempt_at_ms
         FROM core_notifications_deliveries JOIN core_notifications_intents USING(owner,dedupe_key)
         WHERE state='pending' AND push IS NULL",
    )?;
    let rows = query.query_map([], |row| {
        let intent = (
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
            row.get(7)?,
        );
        Ok((intent, (row.get(8)?, row.get(9)?, row.get(10)?)))
    })?;
    Ok(rows.collect::<Result<_, _>>()?)
}
