//! The retained generation can lag a successful ledger commit. Only a
//! verified direct predecessor proves that exactly one receipt was missed.
use super::{Collection, Connection, MAX_BYTES, Row};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, PartialEq, Eq)]
pub enum Relation {
    Same,
    /// Exactly one step ahead, including a first import without a witness.
    Ahead,
    BehindOrUnknown,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Head {
    pub generation: String,
    /// False after the collection was returned to its previous writer.
    pub active: bool,
    pub relation: Relation,
}

struct Version {
    nonce: String,
    encoded: String,
    previous: Option<String>,
    // NULL identifies the original, unlinked snapshots. They do not
    // establish that a generation was the first import.
    active: Option<bool>,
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
            self.component,
            self.owner,
            active,
            nonce,
            encoded,
            previous,
        ))?))
    }

    fn current(&self, db: &Connection) -> Result<(String, bool)> {
        Ok(db.query_row(
            "SELECT generation,active FROM core_records_heads WHERE component=? AND owner=?",
            [self.component, self.owner],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )?)
    }

    fn version(&self, db: &Connection, generation: &str) -> Result<Option<Version>> {
        Ok(db
            .query_row(
                "SELECT nonce,snapshot,previous,active FROM core_records_history
             WHERE component=? AND owner=? AND generation=? AND length(CAST(snapshot AS BLOB))<=?",
                params![self.component, self.owner, generation, 3 * MAX_BYTES],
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

    fn verified_head(
        &self,
        db: &Connection,
        generation: &str,
        active: bool,
    ) -> Result<(Vec<Row>, Version)> {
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
                self.component,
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
        Ok((rows, version))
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
        let (rows, _) = self.verified_head(db, generation, active)?;
        Ok(rows)
    }

    /// Verify the durable head without rewriting the projection. A damaged
    /// projection can subsequently be rebuilt with restore.
    pub fn inspect(&self, db: &Connection, retained: Option<&str>) -> Result<Head> {
        let (generation, active) = self.current(db)?;
        let (_, version) = self.verified_head(db, &generation, active)?;
        let relation = if retained == Some(generation.as_str()) {
            Relation::Same
        } else if version.active.is_some()
            && version.previous.as_deref() == retained
            && (retained.is_some() || active)
        {
            // Only the immediate link is evidence of a single lost receipt.
            // With no witness, require a linked-format first import.
            Relation::Ahead
        } else {
            Relation::BehindOrUnknown
        };
        ensure!(
            self.current(db)?.0 == generation,
            "head changed during inspection"
        );
        Ok(Head {
            generation,
            active,
            relation,
        })
    }

    /// Catch up a missed receipt without choosing a side after a restore.
    /// The host persists the witness before resuming. For any other gap, the witness must come from shared settlement instead.
    pub fn adopt(&self, db: &Connection, retained: &mut Option<String>) -> Result<Head> {
        let head = self.inspect(db, retained.as_deref())?;
        ensure!(
            head.relation != Relation::BehindOrUnknown,
            "record generation requires shared settlement"
        );
        *retained = Some(head.generation.clone());
        Ok(head)
    }
}
