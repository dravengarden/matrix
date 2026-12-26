//! All sessions' widgets move together, while the actors are stopped. The caller
//! must locate them before serving anything. No startup or operator route calls
//! the move in this release.
use std::{path::Path, sync::Arc};

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::params;
use serde::Serialize;
use serde_json::Value;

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
        ledger_place::{Back, Domain, DomainPlace, Place, Table, has, may_move},
        observed_sql as sql,
        session_lineage::purge_list::SessionRows,
    },
};

mod settle;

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
struct WidgetRow {
    session_id: String,
    widget_id: String,
    handle: String,
    revision: i64,
    state_version: i64,
    closed: bool,
    cleared: bool,
    document: String,
    // Bind the review and its saved copy to the lost Object, never a SQL column.
    #[sqlx(skip)]
    #[serde(skip_serializing_if = "Option::is_none")]
    lost_object: Option<String>,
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

#[derive(Clone, Default, PartialEq, Serialize)]
struct Data {
    clears: Vec<Clear>,
    documents: Vec<WidgetRow>,
    clicks: Vec<Interaction>,
}

#[derive(Clone, Serialize)]
pub(in crate::store) struct Rows {
    data: Data,
    // The bytes are in data. During import the pins protect newly staged Objects.
    // During settlement the original ledger rows already hold their Objects.
    #[serde(skip)]
    objects: Vec<Option<DocumentObject>>,
}

#[derive(Clone)]
enum DocumentObject {
    Staged(Arc<ObjectRef>),
    Held(String),
}

impl Rows {
    // Keep the handle and click history. A closed, inline notice cannot be clicked.
    fn close_lost(&mut self) {
        for doc in &mut self.data.documents {
            if doc.lost_object.take().is_some() {
                doc.closed = true;
                doc.document = serde_json::json!({
                    "schema": super::interactions::DOCUMENT_SCHEMA,
                    "title": "Widget document lost",
                    "root": {"type": "text", "text": "The stored document is missing or damaged."}
                })
                .to_string();
            }
        }
    }
}

impl PartialEq for Rows {
    fn eq(&self, other: &Self) -> bool {
        self.data == other.data
    }
}

pub(super) fn cas(db: &Connection) -> Result<LocalCas> {
    let directory = db
        .path()
        .and_then(|path| Path::new(path).parent())
        .context("widgets need a Home directory")?;
    Ok(LocalCas::reader(directory))
}

impl Domain for WidgetTables {
    const FORMAT: u32 = ledger_format::WIDGETS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &SESSION_TABLES;
    const WITH_SESSION: bool = true;
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.widgets
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("only SQLite widgets move")
        };
        let clears: Vec<Clear> =
            sql::query_as("SELECT * FROM session_widget_clears ORDER BY session_id")
                .fetch_all(&db.pool)
                .await?;
        let documents: Vec<WidgetRow> =
            sql::query_as("SELECT * FROM session_widgets ORDER BY session_id,widget_id")
                .fetch_all(&db.pool)
                .await?;
        let clicks: Vec<Interaction> =
            sql::query_as("SELECT * FROM session_widget_interactions ORDER BY session_id,cmid")
                .fetch_all(&db.pool)
                .await?;
        // A person may inspect Main without an open ledger.
        let ledger = Self::place(store).opened();
        tokio::task::spawn_blocking(move || {
            // Staging Main during a choice could recreate a lost Home Object
            // or fail on damaged bytes before a person can inspect either side.
            let ledger = match ledger {
                Some(open) if open.read(has::<Self>)? => None,
                other => other,
            };
            let mut objects = Vec::new();
            for doc in &documents {
                serde_json::from_str::<Value>(&doc.document)?;
                let object = match &ledger {
                    Some(ledger) => match Body::stage(ledger.cas(), doc.document.clone())? {
                        Body::Inline(_) => None,
                        Body::Object(object) => Some(DocumentObject::Staged(Arc::new(object))),
                    },
                    None => None,
                };
                objects.push(object);
            }
            Ok(Rows {
                data: Data {
                    clears,
                    documents,
                    clicks,
                },
                objects,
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
        let mut objects = Vec::new();
        while let Some(r) = rows.next()? {
            let object = r.get::<_, Option<String>>(8)?;
            let (document, held, lost_object) = match object {
                Some(digest) => match cas.read_for_restore(&digest)? {
                    Some(bytes) => (
                        String::from_utf8(bytes)?,
                        Some(DocumentObject::Held(digest)),
                        None,
                    ),
                    None => (String::new(), None, Some(digest)),
                },
                None => (r.get(7)?, None, None),
            };
            objects.push(held);
            documents.push(WidgetRow {
                session_id: r.get(0)?,
                widget_id: r.get(1)?,
                handle: format!("w{}", r.get::<_, i64>(2)?),
                revision: r.get(3)?,
                state_version: r.get(4)?,
                closed: r.get(5)?,
                cleared: r.get(6)?,
                document,
                lost_object,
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
        Ok(Rows {
            data: Data {
                clears,
                documents,
                clicks,
            },
            objects,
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
        ensure!(
            rows.data.documents.len() == rows.objects.len(),
            "missing widget object references"
        );
        for (doc, object) in rows.data.documents.iter().zip(&rows.objects) {
            let number = doc
                .handle
                .strip_prefix('w')
                .context("invalid widget handle")?
                .parse::<i64>()?;
            ensure!(number > 0, "invalid widget number");
            // A tombstone may predate the first generation counter.
            let generation = home::generation(tx, &doc.session_id)? - i64::from(doc.cleared);
            let digest = object.as_ref().map(|o| match o {
                DocumentObject::Staged(object) => object.digest(),
                DocumentObject::Held(digest) => digest.as_str(),
            });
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
        rows.close_lost();
        Ok(rows)
    }

    fn before_clear(tx: &CoreTx<'_, Self>) -> Result<()> {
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
        ])
    }
}

impl SessionRows for WidgetTables {
    fn sessions(db: &Connection) -> Result<Vec<String>> {
        let mut query = db.prepare(
            "SELECT session_id FROM core_widgets_sessions
             UNION SELECT session_id FROM core_widgets_documents
             UNION SELECT session_id FROM core_widgets_clicks",
        )?;
        let rows = query.query_map([], |row| row.get(0))?;
        Ok(rows.collect::<Result<_, _>>()?)
    }

    fn forget(tx: &CoreTx<'_, Self>, session: &str) -> Result<()> {
        home::forget(tx, session)
    }
}

impl Store {
    /// Find the owner before serving any widgets. An uncertain answer closes the domain.
    ///
    /// # Errors
    /// If the Store and Home cannot prove which copy is current.
    pub async fn locate_widgets(&self, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
        self.locate_domain::<WidgetTables>(Some(home.to_owned()))
            .await?;
        self.connect_domain::<WidgetTables>(ledger).await?;
        self.forget_purged_ledger_rows().await?;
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
        may_move::<WidgetTables>(floor, writes)?;
        self.locate_widgets(home, ledger).await?;
        self.move_domain::<WidgetTables>(home, ledger, floor, writes)
            .await
    }

    /// Return the whole domain while actors are stopped.
    ///
    /// # Errors
    /// If the generation differs or any data cannot be returned.
    pub async fn return_widgets(&self, ledger: &Ledger) -> Result<()> {
        self.connect_domain::<WidgetTables>(ledger).await?;
        self.forget_purged_ledger_rows().await?;
        let back = self.go_back::<WidgetTables>().await?;
        self.return_together(vec![back], ledger, Box::new(|_| Ok(())))
            .await
    }
}

#[cfg(test)]
mod tests;
