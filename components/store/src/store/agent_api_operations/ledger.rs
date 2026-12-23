//! The receipts in the Home ledger, and the way there and back.
use std::{
    collections::BTreeSet,
    path::{Path, PathBuf},
    sync::Arc,
};

use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde_json::Value;

use super::{Admission, admission};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx, Ledger},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{Domain, DomainPlace, Home, Place, Return, main},
        observed_sql as sql,
    },
};

pub(in crate::store) struct ReceiptTables;

impl CoreTables for ReceiptTables {
    const NAME: &'static str = "receipts";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_receipts_operations(
            owner TEXT NOT NULL,
            session TEXT NOT NULL,
            operation TEXT NOT NULL,
            request_hash TEXT NOT NULL,
            -- NULL: admitted, and the outcome is unknown.
            result TEXT,
            created_at_ms INTEGER NOT NULL,
            PRIMARY KEY(owner, session, operation)
        ) STRICT;
        -- Sessions that no longer existed at the move. Their receipts stayed
        -- in the main Store, so an operation of theirs must not look new.
        CREATE TABLE core_receipts_left(session TEXT PRIMARY KEY) STRICT;
        -- Present once this ledger, and not the main Store, has the receipts.
        CREATE TABLE core_receipts_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            receipts INTEGER NOT NULL,
            left_receipts INTEGER NOT NULL,
            at_ms INTEGER NOT NULL
        ) STRICT;
    "];
}

/// Owner, session, operation, digest of the request, answer, time.
type Row = (String, String, String, String, Option<String>, i64);

#[derive(Clone, Debug, PartialEq, Eq)]
pub(in crate::store) struct Receipts {
    rows: Vec<Row>,
    left: BTreeSet<String>,
    left_count: i64,
}

/// What a move did, for the person who started it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MovedReceipts {
    pub receipts: i64,
    /// Receipts of sessions that no longer exist. They stay in the main Store.
    pub left_receipts: i64,
    pub left_sessions: i64,
}

const MAIN: &str = "SELECT o.owner_user_id,o.parent_session_id,o.operation_id,o.request_hash,\
     o.result,o.created_at_ms FROM agent_api_operations o \
     WHERE o.owner_user_id<>'matrix.moved' AND ";

impl Domain for ReceiptTables {
    const FORMAT: u32 = ledger_format::RECEIPTS;
    type Rows = Receipts;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.receipts
    }

    async fn read_main(store: &Store) -> Result<Receipts> {
        // A session in the Trash still has its row, and can come back.
        const HERE: &str = "EXISTS(SELECT 1 FROM sessions s WHERE s.id=o.parent_session_id)";
        let here = format!("{MAIN}{HERE}");
        let left = format!(
            "SELECT o.parent_session_id,COUNT(*) FROM agent_api_operations o \
             WHERE o.owner_user_id<>'matrix.moved' AND NOT {HERE} GROUP BY o.parent_session_id"
        );
        let (mut rows, left): (Vec<Row>, Vec<(String, i64)>) = main!(store, db, {
            (
                sql::query_as(&here).fetch_all(&db.pool).await?,
                sql::query_as(&left).fetch_all(&db.pool).await?,
            )
        });
        rows.sort_unstable();
        Ok(Receipts {
            rows,
            left_count: left.iter().map(|(_, count)| count).sum(),
            left: left.into_iter().map(|(session, _)| session).collect(),
        })
    }

    fn read(db: &Connection) -> Result<Receipts> {
        let mut query = db.prepare(
            "SELECT owner,session,operation,request_hash,result,created_at_ms
             FROM core_receipts_operations",
        )?;
        let mut rows = query
            .query_map([], |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                    row.get(5)?,
                ))
            })?
            .collect::<Result<Vec<Row>, _>>()?;
        rows.sort_unstable();
        let left = left(db)?;
        let left_count =
            db.query_row("SELECT left_receipts FROM core_receipts_moved", [], |row| {
                row.get(0)
            })?;
        Ok(Receipts {
            rows,
            left,
            left_count,
        })
    }

    fn write(tx: &CoreTx<'_, Self>, receipts: &Receipts, at_ms: i64) -> Result<()> {
        for (owner, session, operation, hash, result, at) in &receipts.rows {
            tx.prepare_cached("INSERT INTO core_receipts_operations VALUES(?,?,?,?,?,?)")?
                .execute(params![owner, session, operation, hash, result, at])?;
        }
        for session in &receipts.left {
            tx.prepare_cached("INSERT INTO core_receipts_left VALUES(?)")?
                .execute([session])?;
        }
        tx.execute(
            "INSERT INTO core_receipts_moved VALUES(1,?,?,?)",
            params![receipts.rows.len(), receipts.left_count, at_ms],
        )?;
        Ok(())
    }
}

impl Return for ReceiptTables {
    async fn write_main(store: &Store, receipts: Receipts) -> Result<()> {
        main!(store, db, {
            let mut tx = sql::begin(&db.pool).await?;
            for row in &receipts.rows {
                sql::query(
                    "INSERT INTO agent_api_operations (owner_user_id,parent_session_id,\
                     operation_id,request_hash,result,created_at_ms) VALUES ($1,$2,$3,$4,$5,$6) \
                     ON CONFLICT (owner_user_id,parent_session_id,operation_id) DO UPDATE SET \
                     request_hash=excluded.request_hash,result=excluded.result,\
                     created_at_ms=excluded.created_at_ms",
                )
                .bind(&row.0)
                .bind(&row.1)
                .bind(&row.2)
                .bind(&row.3)
                .bind(&row.4)
                .bind(row.5)
                .execute(&mut *tx)
                .await?;
            }
            // Also of sessions that were deleted after the move.
            let all = format!("{MAIN}1=1");
            let mut stored: Vec<Row> = sql::query_as(&all).fetch_all(&mut *tx).await?;
            stored.retain(|row| !receipts.left.contains(&row.1));
            stored.sort_unstable();
            ensure!(stored == receipts.rows, "the returned receipts differ");
            sql::commit(tx).await?;
        });
        Ok(())
    }

    fn clear(tx: &CoreTx<'_, Self>) -> Result<()> {
        tx.execute_batch(
            "DELETE FROM core_receipts_operations;
             DELETE FROM core_receipts_left;
             DELETE FROM core_receipts_moved;",
        )?;
        Ok(())
    }
}

fn left(db: &Connection) -> Result<BTreeSet<String>> {
    let mut query = db.prepare("SELECT session FROM core_receipts_left")?;
    let sessions = query.query_map([], |row| row.get(0))?;
    Ok(sessions.collect::<Result<_, _>>()?)
}

/// Owner, session and operation.
pub(super) type Key = [String; 3];

pub(super) fn key(owner: &str, session: &str, operation: &str) -> Key {
    [owner.into(), session.into(), operation.into()]
}

type Stored = Option<(String, Option<String>)>;

/// The digest and the answer of an operation. An error if its receipt may have
/// stayed in the main Store.
fn stored(db: &Connection, key: &Key) -> Result<Stored> {
    let row = db
        .prepare_cached(
            "SELECT request_hash,result FROM core_receipts_operations
             WHERE owner=? AND session=? AND operation=?",
        )?
        .query_row(rusqlite::params_from_iter(key), |row| {
            Ok((row.get(0)?, row.get(1)?))
        })
        .optional()?;
    if row.is_none() {
        let left: bool = db
            .prepare_cached("SELECT EXISTS(SELECT 1 FROM core_receipts_left WHERE session=?)")?
            .query_row([&key[1]], |row| row.get(0))?;
        ensure!(!left, "the receipts of this deleted session did not move");
    }
    Ok(row)
}

/// The statements on the receipts, as in the main Store.
impl Home {
    pub(super) async fn admit(&self, key: Key, hash: String, now_ms: i64) -> Result<Admission> {
        self.write::<ReceiptTables, _>(move |tx| {
            if let Some((known, result)) = stored(tx, &key)? {
                return admission(&known, &hash, result);
            }
            let [owner, session, operation] = &key;
            tx.execute(
                "INSERT INTO core_receipts_operations VALUES(?,?,?,?,NULL,?)",
                params![owner, session, operation, hash, now_ms],
            )?;
            Ok(Admission::New)
        })
        .await
    }

    pub(super) async fn receipt(self: &Arc<Self>, key: Key) -> Result<Stored> {
        self.read::<ReceiptTables, _>(move |db| stored(db, &key))
            .await
    }

    /// False if the operation was not pending.
    pub(super) async fn finish(&self, key: Key, result: String) -> Result<bool> {
        self.write::<ReceiptTables, _>(move |tx| {
            let [owner, session, operation] = &key;
            Ok(tx.execute(
                "UPDATE core_receipts_operations SET result=?
                 WHERE owner=? AND session=? AND operation=? AND result IS NULL",
                params![result, owner, session, operation],
            )? == 1)
        })
        .await
    }

    /// False if the answer is not `previous`.
    pub(super) async fn reopen(&self, key: Key, previous: String, hash: String) -> Result<bool> {
        self.write::<ReceiptTables, _>(move |tx| {
            let [owner, session, operation] = &key;
            Ok(tx.execute(
                "UPDATE core_receipts_operations SET result=NULL,request_hash=?
                 WHERE owner=? AND session=? AND operation=? AND result=?",
                params![hash, owner, session, operation, previous],
            )? == 1)
        })
        .await
    }

    /// The deleted sessions whose receipts stayed in the main Store.
    pub(super) async fn left_sessions(self: &Arc<Self>) -> Result<BTreeSet<String>> {
        self.read::<ReceiptTables, _>(left).await
    }

    pub(super) async fn supervisions(
        self: &Arc<Self>,
        owner: String,
        before: (i64, String, String),
    ) -> Result<Vec<super::Supervision>> {
        self.read::<ReceiptTables, _>(move |db| {
            let mut query = db.prepare_cached(
                "SELECT session,operation,result,created_at_ms FROM core_receipts_operations
                 WHERE owner=? AND operation LIKE 'sa-%'
                     AND (created_at_ms,operation,session)<(?,?,?)
                 ORDER BY created_at_ms DESC,operation DESC,session DESC LIMIT 100",
            )?;
            let rows = query.query_map(params![owner, before.0, before.1, before.2], |row| {
                Ok((row.get(0)?, row.get(1)?, row.get(2)?, row.get(3)?))
            })?;
            Ok(rows.collect::<Result<_, _>>()?)
        })
        .await
    }
}

impl Store {
    /// Find out where the receipts are, before anything reads them. `home` is
    /// the state directory of the configured Home.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_receipts(&self, home: Option<PathBuf>) -> Result<()> {
        self.locate_domain::<ReceiptTables>(home).await
    }

    pub async fn receipts_place(&self) -> DomainPlace {
        self.place_of::<ReceiptTables>().await
    }

    /// Give receipts that are in the ledger the open Home.
    ///
    /// # Errors
    /// When the receipts are lost.
    pub async fn connect_receipts(&self, ledger: &Ledger) -> Result<()> {
        self.connect_domain::<ReceiptTables>(ledger).await
    }

    /// Move the receipts of all sessions that still exist into the ledger.
    ///
    /// # Errors
    /// `rollback_release_unverified` until this release and this host allow
    /// it. A failure leaves them in the main Store.
    pub async fn move_receipts(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<MovedReceipts> {
        self.move_receipts_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    /// The move of a later release, which writes the format.
    ///
    /// # Errors
    /// Like `move_receipts`.
    #[cfg(any(test, feature = "test-support"))]
    pub async fn move_receipts_for_test(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
    ) -> Result<MovedReceipts> {
        self.move_receipts_as(home, ledger, floor, &[ledger_format::RECEIPTS])
            .await
    }

    async fn move_receipts_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<MovedReceipts> {
        self.move_domain::<ReceiptTables>(home, ledger, floor, writes)
            .await?;
        let ledger = ledger.clone();
        tokio::task::spawn_blocking(move || {
            ledger.read(|db| {
                Ok(db.query_row(
                    "SELECT receipts,left_receipts,(SELECT COUNT(*) FROM core_receipts_left)
                     FROM core_receipts_moved",
                    [],
                    |row| {
                        Ok(MovedReceipts {
                            receipts: row.get(0)?,
                            left_receipts: row.get(1)?,
                            left_sessions: row.get(2)?,
                        })
                    },
                )?)
            })
        })
        .await?
    }

    /// Move the receipts back into the main Store, with all written since.
    ///
    /// # Errors
    /// A failure leaves them where the next start finds them.
    pub async fn return_receipts(&self, ledger: &Ledger) -> Result<()> {
        self.return_domain::<ReceiptTables>(ledger).await
    }
}

/// The answer to a repeated request.
pub(super) fn parsed(result: Option<String>) -> Result<Option<Value>> {
    Ok(result.map(|text| serde_json::from_str(&text)).transpose()?)
}
