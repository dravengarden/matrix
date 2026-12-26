//! Last migration step. Called under the Controller lock, with moves and
//! admission stopped. The old Store is never opened by this reader.
use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, OpenFlags, OptionalExtension as _};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeMap, fs, io::Write as _, path::Path};

use crate::{
    actor_ledger::{CoreTables, HomeWriter},
    ledger_format::{self, HOME_START},
};

mod closure;
mod recovery;
mod rules;
#[cfg(test)]
mod tests;

pub use recovery::Journal;
pub use rules::{Decision, Epochs, Recovery, Step};
use rules::{Evidence, Files, Record};

// Like the epoch and witness, this file stays outside the backup. A completed
// return keeps a negative pin so an old ledger cannot resurrect its proof.
const PIN: &str = "home-start.json";

#[derive(Serialize, Deserialize, PartialEq, Eq)]
#[serde(deny_unknown_fields)]
struct Pin {
    digest: String,
    withdrawn: bool,
}

impl Pin {
    fn of(record: &Record) -> Result<Self> {
        Ok(Self {
            digest: crate::digest::hex_sha256(&serde_json::to_vec(record)?),
            withdrawn: false,
        })
    }

    fn publish(&self, dir: &Path) -> Result<()> {
        let mut tmp = tempfile::NamedTempFile::new_in(dir)?;
        tmp.write_all(&serde_json::to_vec(self)?)?;
        tmp.as_file().sync_all()?;
        tmp.persist(dir.join(PIN))?;
        fs::File::open(dir)?.sync_all()?;
        Ok(())
    }
}

struct Proof;
impl CoreTables for Proof {
    const NAME: &'static str = "start";
    const STEPS: &'static [&'static str] = &["CREATE TABLE core_start_proof(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        record TEXT NOT NULL CHECK(json_valid(record)),
        handled TEXT NOT NULL CHECK(json_valid(handled)),
        withdrawn INTEGER NOT NULL CHECK(withdrawn IN (0,1))
    ) STRICT;"];
}

/// The closing migration supplies the complete required set independently
/// of the ledger under inspection. The host supplies its own reader floor.
pub struct Home<'a> {
    pub dir: &'a Path,
    pub id: &'a str,
    pub floor: &'a Path,
    pub auth: &'a Path,
    pub domains: &'a [&'a str],
}

fn database(path: &Path) -> Result<Connection> {
    ensure!(path.symlink_metadata()?.is_file(), "invalid Home file");
    Ok(Connection::open_with_flags(
        path,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NOFOLLOW,
    )?)
}

fn files(dir: &Path, auth_path: &Path, ledger: &Connection) -> Result<Files> {
    let auth = database(auth_path)?;
    let auth = auth.unchecked_transaction()?;
    let (main, ledger, observed_auth) =
        crate::file_origin::start_witness::settled(dir, ledger, &auth)?;
    Ok(Files {
        main,
        ledger,
        auth: observed_auth,
        auth_move: auth.query_row(
            "SELECT move_id FROM auth_file WHERE id=1 AND format=1",
            [],
            |r| r.get(0),
        )?,
    })
}

fn generations(db: &Connection, domains: &[&str]) -> Result<BTreeMap<String, String>> {
    let mut moves = BTreeMap::new();
    for &name in domains {
        ensure!(
            !name.is_empty()
                && name
                    .bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
            "invalid domain"
        );
        let query = format!("SELECT generation FROM core_{name}_moved WHERE singleton=1");
        let generation: String = db.query_row(&query, [], |r| r.get(0))?;
        ensure!(
            moves.insert(name.to_owned(), generation).is_none(),
            "duplicate domain"
        );
    }
    Ok(moves)
}

fn record(db: &Connection) -> Result<Option<(Record, bool)>> {
    let row: Option<(String, bool)> = db
        .query_row(
            "SELECT record,withdrawn FROM core_start_proof WHERE singleton=1",
            [],
            |r| Ok((r.get(0)?, r.get(1)?)),
        )
        .optional()?;
    row.map(|(text, withdrawn)| Ok((serde_json::from_str(&text)?, withdrawn)))
        .transpose()
}

fn epoch(db: &Connection) -> Result<i64> {
    Ok(db.query_row("SELECT epoch FROM home WHERE singleton=1", [], |r| r.get(0))?)
}

impl Home<'_> {
    fn pin(&self) -> Result<Option<Pin>> {
        let path = self.dir.join(PIN);
        match path.symlink_metadata() {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            result => ensure!(result?.is_file(), "invalid Home pin"),
        }
        Ok(Some(serde_json::from_slice(&fs::read(path)?)?))
    }

    /// Read only. The epoch comes from the existing identity-checked epoch
    /// record. Never substitute the ledger's own epoch when it is missing.
    pub fn inspect(&self, recorded: Option<i64>, fresh: bool) -> Decision {
        self.inspect_as(recorded, fresh, ledger_format::READER)
    }

    fn inspect_as(&self, recorded: Option<i64>, fresh: bool, reader: u32) -> Decision {
        let empty = fs::read_dir(self.dir).is_ok_and(|mut dir| dir.next().is_none());
        if fresh || empty {
            return rules::decide(
                self.id,
                fresh,
                empty
                    && recorded.is_none()
                    && !ledger_format::floor_recorded(self.floor)
                    && matches!(self.auth.symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
                    && reader >= HOME_START,
                None,
            );
        }
        let gather = || -> Result<Evidence> {
            let db = database(&self.dir.join("home.sqlite3"))?;
            let tx = db.unchecked_transaction()?;
            let (record, withdrawn) = record(&tx)?.context("missing proof")?;
            Ok(Evidence {
                pinned: !withdrawn && self.pin()? == Some(Pin::of(&record)?),
                floor: ledger_format::reader_floor(self.floor),
                reader,
                ledger_reader: ledger_format::required_reader(&tx)?
                    .context("missing ledger floor")?,
                epoch: epoch(&tx)?,
                recorded_epoch: recorded.context("missing epoch")?,
                files: files(self.dir, self.auth, &tx)?,
                moved: generations(&tx, self.domains)?,
                record,
            })
        };
        rules::decide(self.id, false, false, gather().ok().as_ref())
    }
}
