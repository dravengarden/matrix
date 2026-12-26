//! Small, single-writer collections. The host binds the component and authenticated
//! user before dispatch. Neither the owner nor the generation is Pack input.
//! Propagate write errors out of the enclosing Core transaction.
use super::{Connection, CoreTables, CoreTx};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

mod recovery;
pub use recovery::Head;

pub struct Tables;

impl CoreTables for Tables {
    const NAME: &'static str = "records";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_records_heads(
            component TEXT NOT NULL, owner TEXT NOT NULL, active INTEGER NOT NULL CHECK(active IN (0,1)),
            generation TEXT NOT NULL, PRIMARY KEY(component,owner)
        ) STRICT;
        CREATE TABLE core_records_rows(
            component TEXT NOT NULL, owner TEXT NOT NULL, key TEXT NOT NULL,
            revision INTEGER NOT NULL, shape TEXT NOT NULL, body TEXT NOT NULL,
            PRIMARY KEY(component,owner,key)
        ) STRICT;
        CREATE INDEX core_records_order ON core_records_rows(component,owner,revision,key);
        CREATE TABLE core_records_history(
            component TEXT NOT NULL, owner TEXT NOT NULL, generation TEXT PRIMARY KEY, nonce TEXT NOT NULL, snapshot TEXT NOT NULL
        ) STRICT;
        CREATE INDEX core_records_versions ON core_records_history(component,owner);
    ", "
        ALTER TABLE core_records_history ADD COLUMN previous TEXT;
        ALTER TABLE core_records_history ADD COLUMN active INTEGER CHECK(active IN (0,1));
    ", "
        ALTER TABLE core_records_heads ADD COLUMN restored INTEGER;
        CREATE TABLE core_records_operations(
            component TEXT NOT NULL, owner TEXT NOT NULL, operation TEXT NOT NULL,
            request TEXT NOT NULL, generation TEXT NOT NULL,
            PRIMARY KEY(component,owner,operation)
        ) STRICT;
    ", "
        ALTER TABLE core_records_operations ADD COLUMN revision INTEGER;
        CREATE UNIQUE INDEX core_records_result ON core_records_operations(component,owner,generation);
        UPDATE core_records_operations AS op SET revision=(
            SELECT json_extract(snapshot,'$[0].revision') FROM core_records_history
            WHERE component=op.component AND owner=op.owner AND generation=op.generation
              AND CASE WHEN json_valid(snapshot) THEN json_array_length(snapshot)=1 ELSE 0 END
        );
    "];
}

#[derive(Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Row {
    pub key: String,
    pub revision: i64,
    pub shape: String,
    pub body: String,
}

/// Only Rust constructs a binding. The validator accepts exactly the readable
/// shapes, and writes always use the current one.
pub struct Collection<'a> {
    pub component: &'static str,
    pub owner: &'a str,
    /// The empty name selects the component's original single document.
    pub document: &'a str,
    pub shape: &'static str,
    pub validate: fn(&str, i64, &Value) -> Result<()>,
}

const MAX_BYTES: usize = 1 << 20;
const MAX_ROWS: usize = 256;
const MAX_INT: i64 = (1_i64 << 53) - 1;

fn bounded(value: &Value, depth: usize) -> bool {
    depth <= 24
        && match value {
            Value::Number(n) => n
                .as_i64()
                .is_some_and(|i| (-MAX_INT..=MAX_INT).contains(&i)),
            Value::Array(items) => items.iter().all(|v| bounded(v, depth + 1)),
            Value::Object(fields) => fields.iter().all(|(k, v)| {
                k != "__proto__" && k.chars().count() <= 200 && bounded(v, depth + 1)
            }),
            _ => true,
        }
}

impl Collection<'_> {
    // Keep the original single-document keys and digests. Component names
    // cannot contain the separator, so named documents cannot alias them.
    fn namespace(&self) -> Result<String> {
        ensure!(
            !self.component.is_empty()
                && !self.component.contains(':')
                && self.component.len() <= 200
                && self.document.len() <= 200
                && !self.owner.is_empty()
                && self.owner.len() <= 200,
            "invalid binding"
        );
        Ok(if self.document.is_empty() {
            self.component.to_owned()
        } else {
            format!("{}:{}", self.component, self.document)
        })
    }

    fn check(&self, rows: &[Row]) -> Result<()> {
        ensure!(rows.len() <= MAX_ROWS, "too many records");
        let mut remaining = MAX_BYTES;
        for row in rows {
            ensure!(
                !row.key.is_empty()
                    && row.key.len() <= 200
                    && !row.shape.is_empty()
                    && row.shape.len() <= 64
                    && (0..=MAX_INT).contains(&row.revision)
                    && row.body.len() <= remaining,
                "record limit"
            );
            remaining -= row.body.len();
            let value = serde_json::from_str(&row.body)?;
            ensure!(bounded(&value, 1), "unsafe record value");
            (self.validate)(&row.shape, row.revision, &value)?;
        }
        Ok(())
    }

    fn indexed(&self, db: &Connection) -> Result<Vec<Row>> {
        let mut stmt = db.prepare(
            "SELECT key,revision,shape,body FROM core_records_rows
            WHERE component=? AND owner=? ORDER BY revision,key LIMIT 257",
        )?;
        let mut cursor = stmt.query(params![self.namespace()?, self.owner])?;
        let mut rows = Vec::new();
        let mut remaining = MAX_BYTES;
        while let Some(r) = cursor.next()? {
            let body = r.get_ref(3)?.as_str()?;
            ensure!(body.len() <= remaining, "record limit");
            remaining -= body.len();
            rows.push(Row {
                key: r.get(0)?,
                revision: r.get(1)?,
                shape: r.get(2)?,
                body: body.into(),
            });
        }
        Ok(rows)
    }

    /// Read in revision order with a stable key tie break. A missing head,
    /// missing row or stale generation is an error even for an empty collection.
    pub fn read(&self, db: &Connection, generation: &str) -> Result<Vec<Row>> {
        let rows = self.snapshot(db, generation, true)?;
        ensure!(rows == self.indexed(db)?, "records need repair");
        Ok(rows)
    }

    fn insert(&self, tx: &CoreTx<'_, Tables>, row: &Row) -> Result<()> {
        tx.execute(
            "INSERT INTO core_records_rows VALUES(?,?,?,?,?,?)",
            params![
                self.namespace()?,
                self.owner,
                row.key,
                row.revision,
                row.shape,
                row.body
            ],
        )?;
        Ok(())
    }

    fn clear(&self, tx: &CoreTx<'_, Tables>) -> Result<()> {
        tx.execute(
            "DELETE FROM core_records_rows WHERE component=? AND owner=?",
            params![self.namespace()?, self.owner],
        )?;
        Ok(())
    }

    // Small collections only. Retain every revision, including the initial
    // import. No garbage collection until there is a host retention policy.
    fn mark(
        &self,
        tx: &CoreTx<'_, Tables>,
        active: bool,
        previous: Option<&str>,
    ) -> Result<String> {
        let nonce: String = tx.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
        self.record_head(tx, active, previous, &nonce)
    }

    fn record_head(
        &self,
        tx: &CoreTx<'_, Tables>,
        active: bool,
        previous: Option<&str>,
        nonce: &str,
    ) -> Result<String> {
        let rows = self.indexed(tx)?;
        self.check(&rows)?;
        let encoded = serde_json::to_string(&rows)?;
        let generation = self.digest(active, nonce, &encoded, previous)?;
        tx.execute(
            "INSERT INTO core_records_history VALUES(?,?,?,?,?,?,?)",
            params![
                self.namespace()?,
                self.owner,
                generation,
                nonce,
                encoded,
                previous,
                active
            ],
        )?;
        tx.execute(
            "INSERT INTO core_records_heads(component,owner,active,generation) VALUES(?,?,?,?) ON CONFLICT(component,owner)
                    DO UPDATE SET active=excluded.active,generation=excluded.generation",
            params![self.namespace()?, self.owner, active, generation],
        )?;
        Ok(generation)
    }

    /// Explicit first import (None), or a new move after a verified return.
    fn import(
        &self,
        tx: &CoreTx<'_, Tables>,
        previous: Option<&str>,
        rows: &[Row],
    ) -> Result<String> {
        self.writable(tx)?;
        if let Some(generation) = previous {
            self.returned(tx, generation)?;
        } else {
            ensure!(tx.query_row("SELECT 1 FROM core_records_heads WHERE component=?1 AND owner=?2 UNION ALL SELECT 1 FROM core_records_history WHERE component=?1 AND owner=?2",
                params![self.namespace()?,self.owner], |_| Ok(())).optional()?.is_none(), "records already initialized");
        }
        ensure!(self.indexed(tx)?.is_empty(), "unexpected records");
        self.check(rows)?;
        for row in rows {
            self.insert(tx, row)?;
        }
        self.mark(tx, true, previous)
    }

    /// Compare both the collection generation and the individual row revision.
    fn put(
        &self,
        tx: &CoreTx<'_, Tables>,
        generation: &str,
        key: &str,
        expected: i64,
        body: &str,
    ) -> Result<String> {
        self.writable(tx)?;
        let rows = self.read(tx, generation)?;
        let old = rows.iter().find(|r| r.key == key);
        ensure!(
            old.map_or(0, |r| r.revision) == expected && expected < MAX_INT,
            "record conflict"
        );
        ensure!(body.len() <= MAX_BYTES, "record too large");
        let row = Row {
            key: key.into(),
            revision: expected + 1,
            shape: self.shape.into(),
            body: body.into(),
        };
        self.check(std::slice::from_ref(&row))?;
        tx.execute(
            "INSERT INTO core_records_rows VALUES(?,?,?,?,?,?) ON CONFLICT(component,owner,key)
            DO UPDATE SET revision=excluded.revision,shape=excluded.shape,body=excluded.body",
            params![
                self.namespace()?,
                self.owner,
                row.key,
                row.revision,
                row.shape,
                row.body
            ],
        )?;
        self.mark(tx, true, Some(generation))
    }

    /// Rebuild the projection only from its authenticated current snapshot.
    pub fn restore(&self, tx: &CoreTx<'_, Tables>, generation: &str) -> Result<()> {
        self.writable(tx)?;
        let rows = self.snapshot(tx, generation, true)?;
        self.clear(tx)?;
        for row in &rows {
            self.insert(tx, row)?;
        }
        self.read(tx, generation)?;
        Ok(())
    }

    /// The caller writes these rows to the previous store in this same commit.
    fn export(&self, tx: &CoreTx<'_, Tables>, generation: &str) -> Result<(String, Vec<Row>)> {
        self.writable(tx)?;
        let rows = self.read(tx, generation)?;
        self.clear(tx)?;
        Ok((self.mark(tx, false, Some(generation))?, rows))
    }

    pub fn returned(&self, db: &Connection, generation: &str) -> Result<()> {
        ensure!(
            self.snapshot(db, generation, false)?.is_empty() && self.indexed(db)?.is_empty(),
            "unexpected returned rows"
        );
        Ok(())
    }
}

/// A row change returns its new revision. A transfer of zero or multiple
/// rows has no single revision, but always has a generation.
#[derive(Debug, PartialEq, Eq)]
pub struct Receipt {
    pub generation: String,
    pub revision: Option<i64>,
}

impl Receipt {
    fn transfer(generation: String, rows: &[Row]) -> Self {
        let revision = match rows {
            [row] => Some(row.revision),
            _ => None,
        };
        Self {
            generation,
            revision,
        }
    }
}

/// Available only for an operation that has no receipt yet. Consuming
/// this handle binds one mutation to that operation and its transaction.
pub struct Change<'a, 'db, 'owner> {
    collection: &'a Collection<'owner>,
    tx: &'a CoreTx<'db, Tables>,
}

impl Change<'_, '_, '_> {
    pub fn import(self, previous: Option<&str>, rows: &[Row]) -> Result<Receipt> {
        let generation = self.collection.import(self.tx, previous, rows)?;
        Ok(Receipt::transfer(generation, rows))
    }

    pub fn put(self, generation: &str, key: &str, expected: i64, body: &str) -> Result<Receipt> {
        let generation = self
            .collection
            .put(self.tx, generation, key, expected, body)?;
        Ok(Receipt {
            generation,
            revision: Some(expected + 1),
        })
    }

    pub fn export(self, generation: &str) -> Result<(Receipt, Vec<Row>)> {
        let (returned, rows) = self.collection.export(self.tx, generation)?;
        Ok((Receipt::transfer(returned, &rows), rows))
    }
}

#[cfg(test)]
mod tests;
