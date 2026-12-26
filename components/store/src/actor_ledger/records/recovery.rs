//! Inspect the current document and handle retries entirely inside Home.
use super::{Change, Collection, Connection, CoreTx, MAX_BYTES, Receipt, Row, Tables};
use crate::file_origin::{has_table, ledger_restored_since, recorded_restore};
use anyhow::{Context as _, Result, ensure};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub generation: String,
    pub active: bool,
    /// Review of an absent document proposes an inactive starting point.
    pub missing: bool,
    /// Absent for generations from before operation tracking.
    pub last_operation: Option<String>,
    pub revision: Option<i64>,
    pub in_doubt: bool,
    /// Review is valid only for this restore, even if another copy
    /// happens to contain the same generation.
    restored: Option<i64>,
}

struct Version {
    nonce: String,
    encoded: String,
    previous: Option<String>,
    // NULL identifies the original, unlinked snapshots.
    active: Option<bool>,
}

// An unopened backup can still contain the last accepted epoch. Use
// the Home observer's file check as well as its durable epoch.
fn in_doubt(db: &Connection, accepted: Option<i64>) -> Result<bool> {
    let dir = db
        .path()
        .map(std::path::Path::new)
        .and_then(std::path::Path::parent)
        .context("records require a Home ledger")?;
    Ok(!has_table(db, "file_restores")? || ledger_restored_since(db, dir, accepted)?)
}

impl Collection<'_> {
    pub(super) fn digest(
        &self,
        active: bool,
        nonce: &str,
        encoded: &str,
        previous: Option<&str>,
    ) -> Result<String> {
        Ok(crate::digest::hex_sha256(&serde_json::to_vec(&(
            self.namespace()?,
            self.owner,
            active,
            nonce,
            encoded,
            previous,
        ))?))
    }

    fn current(&self, db: &Connection) -> Result<(String, bool)> {
        self.find(db)?.context("missing record head")
    }

    fn find(&self, db: &Connection) -> Result<Option<(String, bool)>> {
        Ok(db
            .query_row(
                "SELECT generation,active FROM core_records_heads WHERE component=? AND owner=?",
                params![self.namespace()?, self.owner],
                |r| Ok((r.get(0)?, r.get(1)?)),
            )
            .optional()?)
    }

    fn version(&self, db: &Connection, generation: &str) -> Result<Option<Version>> {
        Ok(db
            .query_row(
                "SELECT nonce,snapshot,previous,active FROM core_records_history
             WHERE component=? AND owner=? AND generation=? AND length(CAST(snapshot AS BLOB))<=?",
                params![self.namespace()?, self.owner, generation, 3 * MAX_BYTES],
                |r| {
                    Ok(Version {
                        nonce: r.get(0)?,
                        encoded: r.get(1)?,
                        previous: r.get(2)?,
                        active: r.get(3)?,
                    })
                },
            )
            .optional()?)
    }

    fn verified_head(&self, db: &Connection, generation: &str, active: bool) -> Result<Vec<Row>> {
        let version = self
            .version(db, generation)?
            .ok_or_else(|| anyhow::anyhow!("missing record history"))?;
        let digest = if let Some(mode) = version.active {
            ensure!(mode == active, "record ownership mismatch");
            self.digest(
                active,
                &version.nonce,
                &version.encoded,
                version.previous.as_deref(),
            )?
        } else {
            ensure!(
                version.previous.is_none(),
                "unlinked generation with predecessor"
            );
            crate::digest::hex_sha256(&serde_json::to_vec(&(
                self.namespace()?,
                self.owner,
                active,
                &version.nonce,
                &version.encoded,
            ))?)
        };
        ensure!(digest == generation, "damaged record history");
        let rows: Vec<Row> = serde_json::from_str(&version.encoded)?;
        self.check(&rows)?;
        ensure!(active || rows.is_empty(), "unexpected returned rows");
        Ok(rows)
    }

    pub(super) fn snapshot(
        &self,
        db: &Connection,
        generation: &str,
        active: bool,
    ) -> Result<Vec<Row>> {
        let (current, mode) = self.current(db)?;
        ensure!(
            current == generation && mode == active,
            "record generation or owner changed"
        );
        self.verified_head(db, generation, active)
    }

    fn accepted(&self, db: &Connection) -> Result<Option<i64>> {
        Ok(db
            .query_row(
                "SELECT restored FROM core_records_heads WHERE component=? AND owner=?",
                params![self.namespace()?, self.owner],
                |row| row.get(0),
            )
            .optional()?
            .flatten())
    }

    pub(super) fn writable(&self, db: &Connection) -> Result<()> {
        ensure!(
            !in_doubt(db, self.accepted(db)?)?,
            "restored records require review"
        );
        Ok(())
    }

    fn head(&self, db: &Connection) -> Result<Head> {
        let restored = recorded_restore(db)?;
        let Some((generation, active)) = self.find(db)? else {
            let epoch = restored.context("missing record head")?;
            // A lost head must never turn surviving evidence into a fresh document.
            let remains: bool = db.query_row(
                "SELECT EXISTS(
                SELECT 1 FROM core_records_history WHERE component=?1 AND owner=?2
                UNION ALL SELECT 1 FROM core_records_rows WHERE component=?1 AND owner=?2
                UNION ALL SELECT 1 FROM core_records_operations WHERE component=?1 AND owner=?2)",
                params![self.namespace()?, self.owner],
                |row| row.get(0),
            )?;
            ensure!(!remains, "missing head with surviving records");
            return Ok(Head {
                generation: self.digest(false, &format!("absent:{epoch}"), "[]", None)?,
                missing: true,
                active: false,
                last_operation: None,
                revision: None,
                in_doubt: true,
                restored,
            });
        };
        self.verified_head(db, &generation, active)?;
        // Only the receipt that produced this head can be the last one.
        let last: Option<(String, Option<i64>)> = db
            .query_row(
                "SELECT operation,revision FROM core_records_operations
             WHERE component=? AND owner=? AND generation=?",
                params![self.namespace()?, self.owner, generation],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (last_operation, revision) =
            last.map_or((None, None), |(id, revision)| (Some(id), revision));
        Ok(Head {
            missing: false,
            last_operation,
            revision,
            generation,
            active,
            in_doubt: in_doubt(db, self.accepted(db)?)?,
            restored,
        })
    }

    /// The head, history and shared restore mark must come from one snapshot.
    pub fn inspect(&self, db: &Connection) -> Result<Head> {
        if db.is_autocommit() {
            self.head(&*db.unchecked_transaction()?)
        } else {
            self.head(db)
        }
    }

    /// Called only on explicit confirmation of the displayed head.
    pub fn accept(&self, tx: &CoreTx<'_, Tables>, shown: &Head) -> Result<()> {
        ensure!(
            shown.in_doubt && self.head(tx)? == *shown && !in_doubt(tx, shown.restored)?,
            "record review changed"
        );
        if shown.missing {
            // Create the reviewed inactive generation without moving the
            // source document. A later import must name this generation.
            let epoch = shown.restored.context("missing restore epoch")?;
            let generation = self.record_head(tx, false, None, &format!("absent:{epoch}"))?;
            ensure!(generation == shown.generation, "record review changed");
        }
        ensure!(
            tx.execute(
                "UPDATE core_records_heads SET restored=?
            WHERE component=? AND owner=? AND generation=?",
                params![
                    shown.restored,
                    self.namespace()?,
                    self.owner,
                    shown.generation
                ]
            )? == 1,
            "record head changed"
        );
        Ok(())
    }

    /// Check the receipt before checking the original revision. A replay
    /// returns the original answer even if the document has since moved on.
    pub fn change(
        &self,
        tx: &CoreTx<'_, Tables>,
        operation: &str,
        request: &impl serde::Serialize,
        apply: impl FnOnce(Change<'_, '_, '_>) -> Result<Receipt>,
    ) -> Result<Receipt> {
        ensure!(
            !operation.trim().is_empty() && operation.len() <= 200,
            "invalid record operation"
        );
        let namespace = self.namespace()?;
        let digest = crate::digest::hex_sha256(&serde_json::to_vec(request)?);
        let saved: Option<(String, Receipt)> = tx
            .query_row(
                "SELECT request,generation,revision FROM core_records_operations
             WHERE component=? AND owner=? AND operation=?",
                params![namespace, self.owner, operation],
                |row| {
                    Ok((
                        row.get(0)?,
                        Receipt {
                            generation: row.get(1)?,
                            revision: row.get(2)?,
                        },
                    ))
                },
            )
            .optional()?;
        if let Some((prior, result)) = saved {
            ensure!(prior == digest, "record operation conflict");
            return Ok(result);
        }
        self.writable(tx)?;
        let result = apply(Change {
            collection: self,
            tx,
        })?;
        ensure!(
            self.current(tx)?.0 == result.generation,
            "unexpected record result"
        );
        tx.execute(
            "INSERT INTO core_records_operations(component,owner,operation,request,generation,revision) VALUES(?,?,?,?,?,?)",
            params![namespace, self.owner, operation, digest, result.generation,result.revision],
        )?;
        Ok(result)
    }
}
