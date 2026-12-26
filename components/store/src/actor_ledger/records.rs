//! Small, single-writer collections. The host binds the component and authenticated
//! user before dispatch. Neither the owner nor the generation is Pack input.
//! Propagate write errors out of the enclosing Core transaction.
use super::{Connection, CoreTables, CoreTx};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};
use serde::{Deserialize, Serialize};
use serde_json::Value;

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
    fn check(&self, rows: &[Row]) -> Result<()> {
        ensure!(
            !self.component.is_empty()
                && !self.owner.is_empty()
                && self.component.len() <= 200
                && self.owner.len() <= 200,
            "invalid binding"
        );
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

    fn digest(&self, active: bool, nonce: &str, snapshot: &str) -> Result<String> {
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&(
            self.component,
            self.owner,
            active,
            nonce,
            snapshot,
        ))?))
    }

    fn snapshot(&self, db: &Connection, generation: &str, active: bool) -> Result<Vec<Row>> {
        let (nonce, encoded): (String,String) = db.query_row(
            "SELECT nonce,snapshot FROM core_records_heads JOIN core_records_history USING(component,owner,generation)
             WHERE component=? AND owner=? AND generation=? AND active=? AND length(CAST(snapshot AS BLOB))<=?",
            params![self.component,self.owner,generation,active,3*MAX_BYTES], |r| Ok((r.get(0)?,r.get(1)?)))?;
        ensure!(
            self.digest(active, &nonce, &encoded)? == generation,
            "damaged record history"
        );
        let rows: Vec<Row> = serde_json::from_str(&encoded)?;
        self.check(&rows)?;
        Ok(rows)
    }

    fn indexed(&self, db: &Connection) -> Result<Vec<Row>> {
        let mut stmt = db.prepare(
            "SELECT key,revision,shape,body FROM core_records_rows
            WHERE component=? AND owner=? ORDER BY revision,key LIMIT 257",
        )?;
        let mut cursor = stmt.query([self.component, self.owner])?;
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
    /// missing row or older ledger is an error even for an empty collection.
    pub fn read(&self, db: &Connection, generation: &str) -> Result<Vec<Row>> {
        let rows = self.snapshot(db, generation, true)?;
        ensure!(rows == self.indexed(db)?, "records need repair");
        Ok(rows)
    }

    fn insert(&self, tx: &CoreTx<'_, Tables>, row: &Row) -> Result<()> {
        tx.execute(
            "INSERT INTO core_records_rows VALUES(?,?,?,?,?,?)",
            params![
                self.component,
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
            [self.component, self.owner],
        )?;
        Ok(())
    }

    // Small collections only. Retain every revision, including the initial
    // import. No garbage collection until there is a host retention policy.
    fn mark(&self, tx: &CoreTx<'_, Tables>, active: bool) -> Result<String> {
        let rows = self.indexed(tx)?;
        self.check(&rows)?;
        let encoded = serde_json::to_string(&rows)?;
        let nonce: String = tx.query_row("SELECT hex(randomblob(16))", [], |r| r.get(0))?;
        let generation = self.digest(active, &nonce, &encoded)?;
        tx.execute(
            "INSERT INTO core_records_history VALUES(?,?,?,?,?)",
            params![self.component, self.owner, generation, nonce, encoded],
        )?;
        tx.execute(
            "INSERT INTO core_records_heads VALUES(?,?,?,?) ON CONFLICT(component,owner)
                    DO UPDATE SET active=excluded.active,generation=excluded.generation",
            params![self.component, self.owner, active, generation],
        )?;
        Ok(generation)
    }

    /// Explicit first import (None), or a new move after a verified return.
    pub fn import(
        &self,
        tx: &CoreTx<'_, Tables>,
        previous: Option<&str>,
        rows: &[Row],
    ) -> Result<String> {
        if let Some(generation) = previous {
            self.returned(tx, generation)?;
        } else {
            ensure!(tx.query_row("SELECT 1 FROM core_records_heads WHERE component=?1 AND owner=?2 UNION ALL SELECT 1 FROM core_records_history WHERE component=?1 AND owner=?2",
                [self.component,self.owner], |_| Ok(())).optional()?.is_none(), "records already initialized");
        }
        ensure!(self.indexed(tx)?.is_empty(), "unexpected records");
        self.check(rows)?;
        for row in rows {
            self.insert(tx, row)?;
        }
        self.mark(tx, true)
    }

    /// Compare both the collection generation and the individual row revision.
    pub fn put(
        &self,
        tx: &CoreTx<'_, Tables>,
        generation: &str,
        key: &str,
        expected: i64,
        body: &str,
    ) -> Result<String> {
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
                self.component,
                self.owner,
                row.key,
                row.revision,
                row.shape,
                row.body
            ],
        )?;
        self.mark(tx, true)
    }

    /// Rebuild the projection only from its authenticated current snapshot.
    pub fn restore(&self, tx: &CoreTx<'_, Tables>, generation: &str) -> Result<()> {
        let rows = self.snapshot(tx, generation, true)?;
        self.clear(tx)?;
        for row in &rows {
            self.insert(tx, row)?;
        }
        self.read(tx, generation)?;
        Ok(())
    }

    /// The caller writes these rows to the previous store in this same commit.
    pub fn export(&self, tx: &CoreTx<'_, Tables>, generation: &str) -> Result<(String, Vec<Row>)> {
        let rows = self.read(tx, generation)?;
        self.clear(tx)?;
        Ok((self.mark(tx, false)?, rows))
    }

    pub fn returned(&self, db: &Connection, generation: &str) -> Result<()> {
        ensure!(
            self.snapshot(db, generation, false)?.is_empty() && self.indexed(db)?.is_empty(),
            "unexpected returned rows"
        );
        Ok(())
    }
}

#[cfg(test)]
mod tests;
