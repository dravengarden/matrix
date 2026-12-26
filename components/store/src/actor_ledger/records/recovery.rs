//! The retained generation can lag a successful ledger commit. Only a
//! verified chain from this component and owner proves which way it lags.
use super::{Collection, Connection, MAX_BYTES, Row};
use anyhow::{Result, ensure};
use rusqlite::{OptionalExtension, params};

#[derive(Debug, PartialEq, Eq)]
pub enum Relation {
    Same,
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

pub enum Choice<'a> {
    Automatic,
    /// An operator chose this exact verified generation after inspection.
    Accept(&'a str),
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

    fn descendant(&self, db: &Connection, head: &Version, retained: Option<&str>) -> Result<bool> {
        let Some(retained) = retained else {
            return Ok(head.active == Some(true) && head.previous.is_none());
        };
        let mut previous = head.previous.clone();
        while let Some(id) = previous {
            // The verified child's digest already commits to this exact id.
            if id == retained {
                return Ok(true);
            }
            let Some(parent) = self.version(db, &id)? else {
                return Ok(false);
            };
            let Some(active) = parent.active else {
                return Ok(false);
            };
            if self.digest(
                active,
                &parent.nonce,
                &parent.encoded,
                parent.previous.as_deref(),
            )? != id
            {
                return Ok(false);
            }
            previous = parent.previous;
        }
        Ok(false)
    }

    /// Verify the durable head without rewriting the projection. A damaged
    /// projection can subsequently be rebuilt with restore.
    pub fn inspect(&self, db: &Connection, retained: Option<&str>) -> Result<Head> {
        let (generation, active) = self.current(db)?;
        let (_, version) = self.verified_head(db, &generation, active)?;
        let relation = if retained == Some(generation.as_str()) {
            Relation::Same
        } else if self.descendant(db, &version, retained)? {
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

    /// Recheck at decision time, then change only the caller's witness.
    /// The host persists it before resuming. Repeating after a crash is safe.
    pub fn adopt(
        &self,
        db: &Connection,
        retained: &mut Option<String>,
        choice: Choice<'_>,
    ) -> Result<Head> {
        let head = self.inspect(db, retained.as_deref())?;
        match choice {
            Choice::Automatic => ensure!(
                head.relation != Relation::BehindOrUnknown,
                "explicit generation choice required"
            ),
            Choice::Accept(id) => ensure!(
                head.generation == id,
                "selected generation is no longer current"
            ),
        }
        *retained = Some(head.generation.clone());
        Ok(head)
    }
}
