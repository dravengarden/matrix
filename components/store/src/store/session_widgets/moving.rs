//! All sessions' widgets move together, while the actors are stopped. The caller
//! must locate them before serving anything. No startup or operator route calls
//! the move in this release.
use std::{path::Path, sync::Arc};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, params};
use serde::Serialize;
use serde_json::{Value, json};

use super::{
    home::{self, WidgetTables},
    interactions::StoredInteraction,
};
use crate::{
    actor_ledger::{Connection, CoreTx, Ledger, LocalCas, ObjectRef},
    ledger_format,
    session_rows::Body,
    store::{
        StorageBackend, Store,
        ledger_place::{Back, Domain, DomainPlace, Place, Table, says},
        observed_sql as sql,
    },
};

const SESSION_TABLES: [&str; 3] = [
    "session_widget_clears",
    "session_widgets",
    "session_widget_interactions",
];

#[derive(Clone, PartialEq, Serialize, sqlx::FromRow)]
struct Clear {
    session_id: String,
    generation: i64,
}

#[derive(Clone, PartialEq, Serialize, sqlx::FromRow)]
struct Document {
    session_id: String,
    widget_id: String,
    handle: String,
    revision: i64,
    state_version: i64,
    closed: bool,
    cleared: bool,
    document: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

#[derive(Clone, PartialEq, Serialize, sqlx::FromRow)]
struct Interaction {
    session_id: String,
    widget_id: String,
    cmid: String,
    revision: i64,
    node_id: String,
    group_key: String,
    signature: String,
    labels: String,
    message: String,
    retired: bool,
    created_at_ms: i64,
    generation: Option<i64>,
    delivery_settled: bool,
}

impl Interaction {
    fn record(&self) -> Result<StoredInteraction> {
        Ok(StoredInteraction {
            cmid: self.cmid.clone(),
            revision: self.revision,
            node_id: self.node_id.clone(),
            group_key: self.group_key.clone(),
            signature: self.signature.clone(),
            labels: serde_json::from_str(&self.labels)?,
            message: self.message.clone(),
            created_at_ms: self.created_at_ms,
        })
    }
}

#[derive(Clone, PartialEq)]
struct Data {
    clears: Vec<Clear>,
    documents: Vec<Document>,
    clicks: Vec<Interaction>,
}

#[derive(Clone)]
pub(in crate::store) struct Rows {
    data: Data,
    // The return includes a witness even if every session was purged.
    returned: Option<String>,
    // Staged before taking the ledger writer. The read-back compares the bytes.
    staged: Vec<Option<Arc<ObjectRef>>>,
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data && self.returned == other.returned
    }
}

fn cas(db: &Connection) -> Result<LocalCas> {
    let directory = db
        .path()
        .and_then(|path| Path::new(path).parent())
        .context("widgets need a Home directory")?;
    Ok(LocalCas::reader(directory))
}

impl Domain for WidgetTables {
    const FORMAT: u32 = ledger_format::WIDGETS;
    const REPEATS: bool = true;
    // Unlike session rows, the return witness must never cascade away.
    const GUARDED: &'static [&'static str] = &["widget_return_witness"];
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.widgets
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only SQLite widgets move")
        };
        let clears: Vec<Clear> =
            sql::query_as("SELECT * FROM session_widget_clears ORDER BY session_id")
                .fetch_all(&db.pool)
                .await?;
        let documents: Vec<Document> =
            sql::query_as("SELECT * FROM session_widgets ORDER BY session_id,widget_id")
                .fetch_all(&db.pool)
                .await?;
        let clicks: Vec<Interaction> =
            sql::query_as("SELECT * FROM session_widget_interactions ORDER BY session_id,cmid")
                .fetch_all(&db.pool)
                .await?;
        let returned =
            sql::query_scalar("SELECT generation FROM widget_return_witness WHERE singleton=1")
                .fetch_optional(&db.pool)
                .await?;
        let ledger = Self::place(store).opened().context("no open Home")?;
        tokio::task::spawn_blocking(move || {
            let mut staged = Vec::new();
            for doc in &documents {
                serde_json::from_str::<Value>(&doc.document)?;
                staged.push(match Body::stage(ledger.cas(), doc.document.clone())? {
                    Body::Inline(_) => None,
                    Body::Object(object) => Some(Arc::new(object)),
                });
            }
            Ok(Rows {
                data: Data {
                    clears,
                    documents,
                    clicks,
                },
                staged,
                returned,
            })
        })
        .await?
    }

    fn read(db: &Connection) -> Result<Rows> {
        let cas = cas(db)?;
        let mut query = db.prepare(
            "SELECT session_id,generation FROM core_widgets_sessions ORDER BY session_id",
        )?;
        let clears = query
            .query_map([], |r| {
                Ok(Clear {
                    session_id: r.get(0)?,
                    generation: r.get(1)?,
                })
            })?
            .collect::<Result<_, _>>()?;
        let mut query = db.prepare(
            "SELECT d.session_id,widget_id,number,revision,state_version,closed,
            d.generation<coalesce(s.generation,0),body,object,created_at_ms,updated_at_ms
            FROM core_widgets_documents d LEFT JOIN core_widgets_sessions s USING(session_id)
            ORDER BY d.session_id,widget_id",
        )?;
        let mut rows = query.query([])?;
        let mut documents = Vec::new();
        while let Some(r) = rows.next()? {
            let document = match r.get::<_, Option<String>>(7)? {
                Some(text) => text,
                None => String::from_utf8(cas.read(&r.get::<_, String>(8)?)?)?,
            };
            documents.push(Document {
                session_id: r.get(0)?,
                widget_id: r.get(1)?,
                handle: format!("w{}", r.get::<_, i64>(2)?),
                revision: r.get(3)?,
                state_version: r.get(4)?,
                closed: r.get(5)?,
                cleared: r.get(6)?,
                document,
                created_at_ms: r.get(9)?,
                updated_at_ms: r.get(10)?,
            });
        }
        let mut query = db.prepare(
            "SELECT session_id,widget_id,record,retired,generation,settled,cmid,created_at_ms
            FROM core_widgets_clicks ORDER BY session_id,cmid",
        )?;
        let mut rows = query.query([])?;
        let mut clicks = Vec::new();
        while let Some(r) = rows.next()? {
            let mut value: Value = serde_json::from_str(&r.get::<_, String>(2)?)?;
            let original = value.get_mut("original_labels").map(Value::take);
            let record: StoredInteraction = serde_json::from_value(value)?;
            let labels = if let Some(Value::String(text)) = original {
                ensure!(
                    serde_json::from_str::<Vec<String>>(&text)? == record.labels,
                    "inconsistent widget labels"
                );
                text
            } else {
                serde_json::to_string(&record.labels)?
            };
            ensure!(
                record.cmid == r.get::<_, String>(6)?
                    && record.created_at_ms == r.get::<_, i64>(7)?,
                "inconsistent widget click"
            );
            clicks.push(Interaction {
                session_id: r.get(0)?,
                widget_id: r.get(1)?,
                cmid: record.cmid,
                revision: record.revision,
                node_id: record.node_id,
                group_key: record.group_key,
                signature: record.signature,
                labels,
                message: record.message,
                retired: r.get(3)?,
                created_at_ms: record.created_at_ms,
                generation: r.get(4)?,
                delivery_settled: r.get(5)?,
            });
        }
        let returned = db
            .query_row("SELECT generation FROM core_widgets_returned", [], |r| {
                r.get(0)
            })
            .optional()?;
        Ok(Rows {
            data: Data {
                clears,
                documents,
                clicks,
            },
            returned,
            staged: vec![],
        })
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, at_ms: i64) -> Result<()> {
        for clear in &rows.data.clears {
            ensure!(clear.generation >= 0, "invalid widget clear count");
            tx.execute(
                "INSERT INTO core_widgets_sessions VALUES(?,?)",
                params![clear.session_id, clear.generation],
            )?;
        }
        for (doc, object) in rows.data.documents.iter().zip(&rows.staged) {
            let number = doc
                .handle
                .strip_prefix('w')
                .context("invalid widget handle")?
                .parse::<i64>()?;
            ensure!(number > 0, "invalid widget number");
            // A tombstone may predate the first generation counter.
            let generation = home::generation(tx, &doc.session_id)? - i64::from(doc.cleared);
            let digest = object.as_ref().map(|o| o.digest());
            if let Some(digest) = digest {
                tx.hold_staged(&home::holder(&doc.session_id, &doc.widget_id), digest)?;
            }
            tx.execute(
                "INSERT INTO core_widgets_documents VALUES(?,?,?,?,?,?,?,?,?,?,?)",
                params![
                    doc.session_id,
                    doc.widget_id,
                    number,
                    generation,
                    doc.revision,
                    doc.state_version,
                    doc.closed,
                    digest.is_none().then_some(&doc.document),
                    digest,
                    doc.created_at_ms,
                    doc.updated_at_ms
                ],
            )?;
        }
        for click in &rows.data.clicks {
            // Keep the original spelling of a legacy JSON array for the way back.
            let mut record = serde_json::to_value(click.record()?)?;
            record["original_labels"] = Value::String(click.labels.clone());
            tx.execute(
                "INSERT INTO core_widgets_clicks VALUES(?,?,?,?,?,?,?,?)",
                params![
                    click.session_id,
                    click.cmid,
                    click.widget_id,
                    click.generation,
                    click.retired,
                    click.delivery_settled,
                    click.created_at_ms,
                    serde_json::to_string(&record)?
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO core_widgets_moved(singleton,at_ms) VALUES(1,?)",
            [at_ms],
        )?;
        Ok(())
    }
}

impl Back for WidgetTables {
    const TABLES: &'static [&'static str] = &[
        "core_widgets_clicks",
        "core_widgets_documents",
        "core_widgets_sessions",
        "core_widgets_moved",
    ];

    fn for_main(db: &Connection) -> Result<Rows> {
        let mut rows = Self::read(db)?;
        rows.returned = Some(current(db)?);
        Ok(rows)
    }

    fn release(tx: &CoreTx<'_, Self>) -> Result<()> {
        let mut query = tx.prepare(
            "SELECT session_id,widget_id FROM core_widgets_documents WHERE object IS NOT NULL",
        )?;
        let holders = query.query_map([], |r| {
            Ok(home::holder(
                &r.get::<_, String>(0)?,
                &r.get::<_, String>(1)?,
            ))
        })?;
        for holder in holders {
            tx.release(&holder?)?;
        }
        Ok(())
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        fn table(
            name: &'static str,
            key: &'static [&'static str],
            rows: &[impl Serialize],
        ) -> Result<Table> {
            Ok(Table {
                name,
                key,
                kept: &[],
                rows: rows
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<Result<_, _>>()?,
            })
        }
        Ok(vec![
            table(SESSION_TABLES[0], &["session_id"], &rows.data.clears)?,
            table(
                SESSION_TABLES[1],
                &["session_id", "widget_id"],
                &rows.data.documents,
            )?,
            table(
                SESSION_TABLES[2],
                &["session_id", "cmid"],
                &rows.data.clicks,
            )?,
            table(
                Self::GUARDED[0],
                &["singleton"],
                &[json!({"singleton":1,"generation":rows.returned})],
            )?,
        ])
    }
}

fn current(db: &Connection) -> Result<String> {
    Ok(
        db.query_row("SELECT generation FROM core_widgets_moved", [], |r| {
            r.get(0)
        })?,
    )
}

fn witness(db: &Connection) -> Result<String> {
    Ok(
        db.query_row("SELECT generation FROM core_widgets_returned", [], |r| {
            r.get(0)
        })?,
    )
}

impl Store {
    async fn widget_witness(&self) -> Result<Option<String>> {
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only SQLite widgets move")
        };
        let query = "SELECT EXISTS(SELECT 1 FROM sqlite_schema
            WHERE type='table' AND name='widget_return_witness')";
        let installed: bool = sql::query_scalar(query).fetch_one(&db.pool).await?;
        if !installed {
            return Ok(None);
        }
        Ok(
            sql::query_scalar("SELECT generation FROM widget_return_witness WHERE singleton=1")
                .fetch_optional(&db.pool)
                .await?,
        )
    }

    /// Check both copies before allowing the common reader to finish a pending mark.
    /// In particular an empty ledger from a different move cannot finish a return.
    async fn check_widgets(&self, ledger: &Ledger) -> Result<()> {
        let mark = self.moved_mark::<WidgetTables>().await?;
        let previous = self.widget_witness().await?;
        let look = ledger.clone();
        tokio::task::spawn_blocking(move || {
            look.read(|db| {
                let Some(here) = says(db, "core_widgets_moved")? else {
                    ensure!(
                        mark.is_none() && previous.is_none(),
                        "missing widget ledger"
                    );
                    return Ok(());
                };
                if here {
                    let generation = current(db)?;
                    ensure!(
                        !generation.is_empty()
                            && mark
                                .as_ref()
                                .is_some_and(|m| m == &format!("moved:{generation}")
                                    || m == &format!("moving:{generation}")),
                        "another widget move"
                    );
                    let last = witness(db)?;
                    ensure!(
                        previous.as_ref() == Some(&last) || previous.as_ref() == Some(&generation),
                        "missing or stale widget witness"
                    );
                } else {
                    let last = witness(db)?;
                    let first =
                        last.starts_with("initial:") && previous.is_none() && mark.is_none();
                    ensure!(
                        first || previous.as_ref() == Some(&last),
                        "another widget return"
                    );
                    ensure!(
                        mark.is_none_or(|m| m.starts_with("moving:") && m.len() > 7),
                        "widgets missing from the ledger"
                    );
                    for table in [
                        "core_widgets_documents",
                        "core_widgets_sessions",
                        "core_widgets_clicks",
                    ] {
                        ensure!(
                            says(db, table)? == Some(false),
                            "unmarked or missing widget rows"
                        );
                    }
                }
                Ok(())
            })
        })
        .await?
    }

    /// Both transfers install all guards before publishing a mark. A purge can
    /// cascade through the old session rows only once the transfer has ended.
    async fn fence_widgets(&self) -> Result<()> {
        self.fence_deletions::<WidgetTables>(&SESSION_TABLES)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after widget deletion fences")?;
        self.fence_moved::<WidgetTables>(&SESSION_TABLES, &["INSERT", "UPDATE"])
            .await?;
        self.fence_moved::<WidgetTables>(WidgetTables::GUARDED, &["INSERT", "UPDATE", "DELETE"])
            .await
    }

    /// Find the owner before serving any widgets. An uncertain answer closes the domain.
    ///
    /// # Errors
    /// If the Store and Home cannot prove which copy is current.
    pub async fn locate_widgets(&self, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        // Shared restore settlement belongs at this boundary. Until a choice
        // has been recorded, a mismatch must keep both copies untouched.
        if let Err(error) = self.check_widgets(ledger).await {
            self.close_domain::<WidgetTables>("cannot establish the widget generation")
                .await;
            return Err(error);
        }
        if self.moved_mark::<WidgetTables>().await?.is_some() {
            self.fence_widgets().await?;
        }
        self.locate_domain::<WidgetTables>(Some(home.to_owned()))
            .await?;
        self.connect_domain::<WidgetTables>(ledger).await?;
        self.forget_purged_widgets().await?;
        Ok(self.place_of::<WidgetTables>().await)
    }

    /// Move all widgets at a stopped start, after the sessions and work.
    ///
    /// # Errors
    /// Until a later release and the rollback floor both admit the format.
    pub async fn move_widgets(&self, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
        self.move_widgets_as(home, ledger, floor, ledger_format::WRITES)
            .await
    }

    async fn move_widgets_as(
        &self,
        home: &Path,
        ledger: &Ledger,
        floor: &Path,
        writes: &'static [u32],
    ) -> Result<()> {
        ensure!(
            writes.contains(&ledger_format::WIDGETS)
                && ledger_format::reader_floor(floor) >= ledger_format::WIDGETS,
            "rollback_release_unverified"
        );
        if self.locate_widgets(home, ledger).await? == DomainPlace::Home {
            return Ok(());
        }
        let StorageBackend::Sqlite(db) = &self.backend else {
            bail!("only SQLite widgets move")
        };
        let look = ledger.clone();
        let last = tokio::task::spawn_blocking(move || {
            look.install_core::<WidgetTables>()?;
            look.read(witness)
        })
        .await??;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after widget ledger preparation")?;
        let prepare = "CREATE TABLE IF NOT EXISTS widget_return_witness(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL
        ) STRICT";
        sql::query(prepare).execute(&db.pool).await?;
        sql::query("INSERT OR IGNORE INTO widget_return_witness VALUES(1,?)")
            .bind(last)
            .execute(&db.pool)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("after widget witness")?;
        self.fence_widgets().await?;
        self.move_domain::<WidgetTables>(home, ledger, floor, writes)
            .await
    }

    /// Retry the Home half of a committed SQLite purge, including on restart.
    /// An older Store may lack the session. Only a purge receipt lets us forget it.
    pub(in crate::store) async fn forget_purged_widgets(&self) -> Result<()> {
        let stay = self.stay::<WidgetTables>().await?;
        let Some(ledger) = stay.home() else {
            return Ok(());
        };
        let sessions = ledger
            .read::<WidgetTables, _>(|db| {
                let mut query = db.prepare(
                    "SELECT session_id FROM core_widgets_sessions
                 UNION SELECT session_id FROM core_widgets_documents
                 UNION SELECT session_id FROM core_widgets_clicks",
                )?;
                let rows = query.query_map([], |row| row.get(0))?;
                Ok(rows.collect::<Result<Vec<String>, _>>()?)
            })
            .await?;
        let purged = self.missing_sessions(sessions).await?.purged;
        if purged.is_empty() {
            return Ok(());
        }
        ledger
            .write::<WidgetTables, _>(move |tx| {
                for session in purged {
                    home::forget(tx, &session)?;
                }
                Ok(())
            })
            .await
    }

    /// Return the whole domain while actors are stopped.
    ///
    /// # Errors
    /// If the generation differs or any data cannot be returned.
    pub async fn return_widgets(&self, ledger: &Ledger) -> Result<()> {
        self.check_widgets(ledger).await?;
        self.forget_purged_widgets().await?;
        let back = self.go_back::<WidgetTables>().await?;
        self.fence_widgets().await?;
        self.return_together(vec![back], ledger, Box::new(|_| Ok(())))
            .await
    }
}

#[cfg(test)]
mod tests;
