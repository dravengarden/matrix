//! The copy that the main Store keeps while the ledger has the catalog.
//!
//! Statements there join the catalog with sessions, accounts and supply, and
//! have foreign keys to it. Each change therefore writes both: it prepares the
//! main Store in one transaction, with every check that belongs there, lets
//! the owner's actor decide, and commits the transaction only then. What a
//! process that ends in between still owes the main Store is in the ledger.
use super::{
    Command, Owed, OwedAudit, OwedFolder, Reply, Write,
    change::Change,
    decide,
    place::Turn,
    rows::{CatalogTables, Cell, Domain, Rows, StoredRow, TABLES, Table},
};
use crate::store::{
    PostgresStorage, SqliteStorage, StorageBackend, Store,
    ledger_place::MARKS,
    observed_sql as sql,
    preferences::rows::{Approval, Audit},
};
use anyhow::{Context as _, Result, bail, ensure};
use sqlx::Row as _;
use std::{
    cell::RefCell,
    collections::{BTreeMap, BTreeSet},
};

/// Before the owner, in the rows that say which write the copy has. They stand
/// beside the mark of the move.
const POSITION: &str = "catalog:";

/// What one change took from outside the rows, so that the actor gets it too.
#[derive(Default)]
struct Taken {
    ids: Vec<String>,
    approval: Option<String>,
}

tokio::task_local! { static TAKEN: RefCell<Taken>; }

/// Run one change and note the IDs and the approval that it takes.
pub(in crate::store) async fn noting<T>(work: impl Future<Output = T>) -> T {
    TAKEN.scope(RefCell::default(), work).await
}

/// This change made a new ID.
pub(in crate::store) fn note_id(id: &str) {
    let _ = TAKEN.try_with(|taken| taken.borrow_mut().ids.push(id.to_owned()));
}

/// This change has the approval of the adoption with this digest.
pub(in crate::store) fn note_approval(digest: String) {
    let _ = TAKEN.try_with(|taken| taken.borrow_mut().approval = Some(digest));
}

/// The booleans and numbers of both databases as text.
fn query(table: &Table, kind: &str, owned: bool) -> String {
    let columns: Vec<_> = table
        .columns
        .iter()
        .map(|(_, name)| match *name {
            "archived" => "CAST(CAST(archived AS INTEGER) AS TEXT)".into(),
            name => format!("CAST({name} AS TEXT)"),
        })
        .collect();
    let filter = if owned { " WHERE owner_user_id=$1" } else { "" };
    format!(
        "SELECT {} FROM {}{filter}",
        columns.join(","),
        table.main(kind)
    )
}

fn is_number(name: &str) -> bool {
    name == "archived" || name == "schema_version" || name.ends_with("revision")
}

fn key<'a>(table: &Table, cells: &'a [Cell]) -> Vec<&'a Cell> {
    let columns = table.columns.iter().zip(cells);
    columns
        .filter(|((_, name), _)| table.key.contains(name))
        .map(|(_, cell)| cell)
        .collect()
}

fn insert(table: &Table, kind: &str) -> String {
    let names: Vec<_> = table.columns.iter().map(|(_, name)| *name).collect();
    let values: Vec<_> = (1..=names.len()).map(|n| format!("${n}")).collect();
    let changed: Vec<_> = names
        .iter()
        .filter(|name| !table.key.contains(name))
        .map(|name| format!("{name}=excluded.{name}"))
        .collect();
    format!(
        "INSERT INTO {}({}) VALUES({}) ON CONFLICT({}) DO UPDATE SET {}",
        table.main(kind),
        names.join(","),
        values.join(","),
        table.key.join(","),
        changed.join(",")
    )
}

fn delete(table: &Table, kind: &str) -> String {
    let key: Vec<_> = table
        .key
        .iter()
        .enumerate()
        .map(|(n, name)| format!("{name}=${}", n + 1))
        .collect();
    format!(
        "DELETE FROM {} WHERE {}",
        table.main(kind),
        key.join(" AND ")
    )
}

macro_rules! copy {
    ($storage:ty, $db:ty) => {
        impl $storage {
            /// The catalog of one owner, or of all.
            async fn catalog_rows(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: Option<&str>,
            ) -> Result<Domain> {
                let mut rows: Vec<StoredRow> = Vec::new();
                for table in &TABLES {
                    for &kind in table.kinds() {
                        let text = query(table, kind, owner.is_some());
                        let mut query = sql::query(&text);
                        if let Some(owner) = owner {
                            query = query.bind(owner);
                        }
                        for row in query.fetch_all(&mut **tx).await? {
                            let mut cells = Vec::with_capacity(table.columns.len());
                            for (index, (_, name)) in table.columns.iter().enumerate() {
                                let text: Option<String> = row.try_get(index)?;
                                cells.push(match text {
                                    None => Cell::Null,
                                    Some(text) if is_number(name) => Cell::Number(text.parse()?),
                                    Some(text) => Cell::Text(text),
                                });
                            }
                            rows.push((table.ledger, kind, cells));
                        }
                    }
                }
                Ok(Domain::new(rows))
            }

            /// Make the tables have exactly these rows.
            async fn put_catalog(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                rows: &Domain,
            ) -> Result<()> {
                let present = self.catalog_rows(tx, None).await?;
                if present == *rows {
                    return Ok(());
                }
                let old: BTreeSet<_> = present.rows().iter().collect();
                let new: BTreeSet<_> = rows.rows().iter().collect();
                tracing::info!(
                    rows = new.difference(&old).count(),
                    "the copy of the catalog follows the ledger"
                );
                // The rows that others refer to go last.
                for table in TABLES.iter().rev() {
                    let of = |row: &&&StoredRow| row.0 == table.ledger;
                    let kept: BTreeSet<_> = new
                        .iter()
                        .filter(of)
                        .map(|row| (row.1, key(table, &row.2)))
                        .collect();
                    for row in old.difference(&new).filter(of) {
                        let key = key(table, &row.2);
                        if kept.contains(&(row.1, key.clone())) {
                            continue;
                        }
                        let text = delete(table, row.1);
                        let mut query = sql::query(&text);
                        for cell in key {
                            query = match cell {
                                Cell::Null => bail!("a key without a value"),
                                Cell::Number(number) => query.bind(*number),
                                Cell::Text(text) => query.bind(text.as_str()),
                            };
                        }
                        query.execute(&mut **tx).await?;
                    }
                }
                for table in &TABLES {
                    for row in new.difference(&old).filter(|row| row.0 == table.ledger) {
                        let text = insert(table, row.1);
                        let mut query = sql::query(&text);
                        for ((_, name), cell) in table.columns.iter().zip(&row.2) {
                            query = match cell {
                                Cell::Null => query.bind(None::<String>),
                                Cell::Number(number) if *name == "archived" => {
                                    query.bind(*number != 0)
                                }
                                Cell::Number(number) => query.bind(*number),
                                Cell::Text(text) => query.bind(text.as_str()),
                            };
                        }
                        query.execute(&mut **tx).await?;
                    }
                }
                ensure!(
                    self.catalog_rows(tx, None).await? == *rows,
                    "the copy of the catalog differs from the ledger"
                );
                Ok(())
            }

            /// Commit a change of the catalog. If the ledger has it, the
            /// owner's actor decides on the same change first, and stores what
            /// this transaction still owes. A failure before that leaves both
            /// as they were.
            pub(in crate::store) async fn commit_catalog(
                &self,
                tx: sqlx::Transaction<'_, $db>,
                turn: &Turn<'_>,
                owner: &str,
                change: Change,
                operations: &[&str],
            ) -> Result<()> {
                self.commit_catalog_owing(tx, turn, owner, change, operations, true)
                    .await
            }

            /// Without `folders` the library writes the folders of the change,
            /// and this transaction has not touched them.
            pub(in crate::store) async fn commit_catalog_owing(
                &self,
                mut tx: sqlx::Transaction<'_, $db>,
                turn: &Turn<'_>,
                owner: &str,
                change: Change,
                operations: &[&str],
                folders: bool,
            ) -> Result<()> {
                let Some(home) = turn.home() else {
                    return Ok(sql::commit(tx).await?);
                };
                let commands = turn.commands()?;
                // Whatever ends this early, the next one repairs the copy
                // first: it differs, or the ledger may be ahead.
                let doubt = turn.doubt(owner);
                let of = owner.to_owned();
                let before = home
                    .read::<CatalogTables, _>(move |db| Rows::read(db, &of))
                    .await?;
                let taken = TAKEN.try_with(RefCell::take).unwrap_or_default();
                let command = Command {
                    change,
                    ids: taken.ids,
                    approval: taken.approval,
                };
                let (reply, after) = decide(owner, &before, &command);
                let done = match reply {
                    Reply::Stored(done) => done,
                    Reply::Refused(reason) => bail!(reason),
                    Reply::Settled => bail!("unexpected answer of the catalog"),
                };
                let changes = after.is_some();
                ensure!(
                    self.catalog_rows(&mut tx, Some(owner)).await?
                        == after.unwrap_or(before).domain(owner),
                    "the main Store and the ledger make different catalogs of this change"
                );
                if !changes {
                    sql::commit(tx).await?;
                    doubt.end();
                    return Ok(());
                }
                let write = Write {
                    owed: self
                        .owed(&mut tx, turn, owner, &command.change, operations, folders)
                        .await?,
                    id: format!("{:032x}", rand::random::<u128>()),
                    command,
                };
                let id = write.id.clone();
                match commands.write(owner, write).await? {
                    Reply::Stored(stored) if stored == done => {}
                    Reply::Refused(reason) => bail!(reason),
                    _ => bail!("the ledger made something else of this change"),
                }
                self.put_position(&mut tx, owner, &id).await?;
                #[cfg(any(test, feature = "test-support"))]
                crate::store::preferences::faults::hit("before the main commit")?;
                sql::commit(tx).await?;
                doubt.end();
                if let Err(error) = commands.settled(owner, &id).await {
                    // The next start does it.
                    tracing::warn!(%error, "a settled change of the catalog stays open");
                }
                Ok(())
            }

            /// The last write of this owner that the copy has.
            async fn put_position(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                owner: &str,
                write: &str,
            ) -> Result<()> {
                sql::query(
                    "INSERT INTO agent_api_operations \
                     (owner_user_id,parent_session_id,operation_id,request_hash,created_at_ms) \
                     VALUES ($1,'',$2,$3,0) ON CONFLICT \
                     (owner_user_id,parent_session_id,operation_id) \
                     DO UPDATE SET request_hash=excluded.request_hash",
                )
                .bind(MARKS)
                .bind(format!("{POSITION}{owner}"))
                .bind(write)
                .execute(&mut **tx)
                .await?;
                Ok(())
            }

            async fn owed(
                &self,
                tx: &mut sqlx::Transaction<'_, $db>,
                turn: &Turn<'_>,
                owner: &str,
                change: &Change,
                operations: &[&str],
                folders: bool,
            ) -> Result<Owed> {
                let mut owed = Owed::default();
                for operation in operations {
                    let approval: Option<Approval> = sql::query_as(
                        "SELECT proof_id,digest FROM portolan_approvals WHERE owner_id=$1 AND operation_id=$2",
                    )
                    .bind(owner)
                    .bind(*operation)
                    .fetch_optional(&mut **tx)
                    .await?;
                    owed.approvals
                        .extend(approval.map(|row| ((*operation).to_owned(), row)));
                }
                let audits: Vec<(i64, String)> = sql::query_as(
                    "SELECT revision,operation_id FROM portolan_audit WHERE revision>$1 AND owner_id=$2 ORDER BY revision",
                )
                .bind(turn.journal())
                .bind(owner)
                .fetch_all(&mut **tx)
                .await?;
                for (revision, operation) in audits {
                    let audit: Audit = sql::query_as(
                        "SELECT digest,actor,privileged,accepted_ms,projection,proof_id FROM portolan_audit WHERE revision=$1",
                    )
                    .bind(revision)
                    .fetch_one(&mut **tx)
                    .await?;
                    owed.audits.push(OwedAudit { operation, audit });
                }
                if let Change::Replace(change) = change
                    && folders
                {
                    for id in &change.selected.folders {
                        let (revision, defaults) = sql::query_as(
                            "SELECT folder_revision,defaults_json FROM session_folders WHERE owner_user_id=$1 AND id=$2",
                        )
                        .bind(owner)
                        .bind(id)
                        .fetch_one(&mut **tx)
                        .await?;
                        owed.folders.push(OwedFolder {
                            id: id.clone(),
                            revision,
                            defaults,
                        });
                    }
                }
                Ok(owed)
            }

            /// What the ledger has and the tables may lack. Repeating it
            /// changes nothing.
            async fn repair_catalog(
                &self,
                rows: &Domain,
                owed: &[(String, String, Owed)],
                newest: &[(String, String)],
            ) -> Result<()> {
                let mut tx = self.policy_write_tx("agents::repair_catalog").await?;
                self.put_catalog(&mut tx, rows).await?;
                for (owner, write) in newest {
                    self.put_position(&mut tx, owner, write).await?;
                }
                for (owner, _, owed) in owed {
                    for (operation, approval) in &owed.approvals {
                        self.record_approval(&mut tx, owner, operation, approval)
                            .await?;
                    }
                    for OwedAudit { operation, audit } in &owed.audits {
                        self.record_audit(&mut tx, owner, operation, audit).await?;
                    }
                    for folder in &owed.folders {
                        // Each update of a folder raises its revision. One that
                        // has it has this change, or a later one.
                        sql::query(
                            "UPDATE session_folders SET defaults_json=$4 WHERE owner_user_id=$1 AND id=$2 AND folder_revision=$3",
                        )
                        .bind(owner)
                        .bind(&folder.id)
                        .bind(folder.revision - 1)
                        .bind(&folder.defaults)
                        .execute(&mut *tx)
                        .await?;
                    }
                }
                Ok(sql::commit(tx).await?)
            }
        }
    };
}
copy!(PostgresStorage, sqlx::Postgres);
copy!(SqliteStorage, sqlx::Sqlite);

macro_rules! both {
    ($store:expr, $db:ident, $body:expr) => {
        match &$store.backend {
            StorageBackend::Postgres($db) => $body,
            StorageBackend::Sqlite($db) => $body,
        }
    };
}

impl Store {
    /// The catalog of all owners in the main Store.
    ///
    /// # Errors
    /// When a row cannot be read.
    pub async fn main_catalog(&self) -> Result<Domain> {
        both!(self, db, {
            let mut tx = sql::begin(&db.pool).await?;
            let rows = db.catalog_rows(&mut tx, None).await?;
            sql::rollback(tx).await?;
            Ok(rows)
        })
    }

    /// Give the main Store exactly these rows.
    pub(super) async fn put_main_catalog(&self, rows: &Domain) -> Result<()> {
        both!(self, db, db.repair_catalog(rows, &[], &[]).await)
    }

    pub(super) async fn repair_main_catalog(
        &self,
        rows: &Domain,
        owed: &[(String, String, Owed)],
        newest: &[(String, String)],
    ) -> Result<()> {
        both!(self, db, db.repair_catalog(rows, owed, newest).await)
    }

    /// For each owner the last write that the main Store has.
    pub(super) async fn catalog_positions(&self) -> Result<BTreeMap<String, String>> {
        let rows: Vec<(String, String)> = both!(self, db, {
            sql::query_as(
                "SELECT operation_id,request_hash FROM agent_api_operations \
                 WHERE owner_user_id=$1 AND parent_session_id=''",
            )
            .bind(MARKS)
            .fetch_all(&db.pool)
            .await?
        });
        let of = |(id, write): (String, String)| Some((id.strip_prefix(POSITION)?.into(), write));
        Ok(rows.into_iter().filter_map(of).collect())
    }

    /// The newest number of the journal.
    pub(super) async fn journal_end(&self) -> Result<i64> {
        let end: Option<i64> = both!(self, db, {
            sql::query_scalar("SELECT accepted FROM portolan_watermark WHERE singleton=1")
                .fetch_optional(&db.pool)
                .await
                .context("reading the journal")?
        });
        Ok(end.unwrap_or_default())
    }
}
