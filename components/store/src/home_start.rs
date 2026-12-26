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
mod retire;
pub use retire::Retirement;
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
    const STEPS: &'static [&'static str] = &[
        "CREATE TABLE core_start_proof(
        singleton INTEGER PRIMARY KEY CHECK(singleton=1),
        record TEXT NOT NULL CHECK(json_valid(record)),
        handled TEXT NOT NULL CHECK(json_valid(handled)),
        withdrawn INTEGER NOT NULL CHECK(withdrawn IN (0,1))
    ) STRICT;
    CREATE TABLE core_start_retired(
        digest TEXT PRIMARY KEY, evidence TEXT NOT NULL, previous TEXT
    ) STRICT;",
        "CREATE TABLE core_start_legacy(
        domain TEXT PRIMARY KEY, at_ms INTEGER NOT NULL, generation TEXT NOT NULL UNIQUE
    ) STRICT;",
    ];
}

/// The closing migration supplies the complete required set independently
/// of the ledger under inspection. The host supplies its own reader floor.
pub struct Home<'a> {
    pub dir: &'a Path,
    pub id: &'a str,
    pub floor: &'a Path,
    pub auth: &'a Path,
    /// Read only when sealing or reviewing a settlement. Ordinary startup never opens this file.
    pub main: &'a Path,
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

enum Marks {
    Compare,
    Seal,
    Inspect,
}

// The one-way movers still use their original positional INSERTs. Add the
// generation beside those marks, never rewrite a released schema or its rows.
fn legacy(db: &Connection, name: &str, at: i64, mode: &Marks) -> Result<String> {
    ensure!(at > 0, "invalid legacy move");
    match mode {
        Marks::Compare => return Ok(format!("installed:{at}")),
        Marks::Seal => {
            db.execute(
                "INSERT INTO core_start_legacy VALUES(?,?,?) ON CONFLICT(domain) DO NOTHING",
                (name, at, uuid::Uuid::new_v4().simple().to_string()),
            )?;
        }
        Marks::Inspect => {}
    }
    let generation: String = db.query_row(
        "SELECT generation FROM core_start_legacy WHERE domain=? AND at_ms=?",
        (name, at),
        |r| r.get(0),
    )?;
    ensure!(!generation.is_empty(), "missing legacy generation");
    Ok(format!("{at}:{generation}"))
}

fn generation(db: &Connection, name: &str, mode: &Marks) -> Result<String> {
    ensure!(
        !name.is_empty()
            && name
                .bytes()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'_'),
        "invalid domain"
    );
    let table = format!("core_{name}_moved");
    let versioned: bool = db.query_row(
        "SELECT EXISTS(SELECT 1 FROM pragma_table_info(?) WHERE name='generation')",
        [&table],
        |r| r.get(0),
    )?;
    let generation: String = if versioned {
        db.query_row(
            &format!("SELECT generation FROM {table} WHERE singleton=1"),
            [],
            |r| r.get(0),
        )?
    } else {
        ensure!(
            matches!(
                name,
                "receipts"
                    | "experiments"
                    | "pins"
                    | "preferences"
                    | "signal"
                    | "translations"
                    | "library_orders"
                    | "library_folders"
                    | "library_drafts"
                    | "notifications"
                    | "acknowledgements"
            ),
            "missing domain generation"
        );
        let at: i64 = db.query_row(
            &format!("SELECT at_ms FROM {table} WHERE singleton=1"),
            [],
            |r| r.get(0),
        )?;
        legacy(db, name, at, mode)?
    };
    Ok(generation)
}

fn generations(
    db: &Connection,
    domains: &[&str],
    mode: &Marks,
) -> Result<BTreeMap<String, String>> {
    let mut moves = BTreeMap::new();
    for &name in domains {
        let generation = generation(db, name, mode).with_context(|| format!("read {name} move"))?;
        ensure!(
            moves.insert(name.to_owned(), generation).is_none(),
            "duplicate domain"
        );
    }
    // Independently catch an incomplete closing inventory. An installed
    // but empty marker can be the residue of a failed or returned move.
    let mut markers = db.prepare(
        "SELECT name FROM sqlite_schema WHERE type='table' AND name GLOB 'core_*_moved'",
    )?;
    for table in markers.query_map([], |r| r.get::<_, String>(0))? {
        let table = table?;
        let name = &table["core_".len()..table.len() - "_moved".len()];
        if !moves.contains_key(name) {
            ensure!(
                table
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || c == b'_'),
                "invalid marker table"
            );
            let present: bool =
                db.query_row(&format!("SELECT EXISTS(SELECT 1 FROM {table})"), [], |r| {
                    r.get(0)
                })?;
            ensure!(!present, "unlisted domain {name}");
        }
    }
    Ok(moves)
}

#[derive(Serialize)]
struct SessionOwner {
    owner: String,
    generation: u64,
    deleted: bool,
}

fn session_owners(db: &Connection) -> Result<BTreeMap<String, SessionOwner>> {
    let mut query = db.prepare(
        "SELECT session_id,owner,generation,
         EXISTS(SELECT 1 FROM deleted WHERE actor='session:' || session_id)
         FROM core_session_owners",
    )?;
    let rows = query.query_map([], |r| {
        Ok((
            r.get(0)?,
            SessionOwner {
                owner: r.get(1)?,
                generation: r.get(2)?,
                deleted: r.get(3)?,
            },
        ))
    })?;
    Ok(rows.collect::<rusqlite::Result<_>>()?)
}

// Zero is only a comparison sentinel. Preserve the actual owner and
// generation, including Hub owners, in the review.
fn active_owners(all: &BTreeMap<String, SessionOwner>) -> BTreeMap<String, u64> {
    all.iter()
        .filter(|(_, row)| !row.deleted)
        .map(|(id, row)| {
            let settled = row.owner == "actor" && !id.is_empty();
            (id.clone(), if settled { row.generation } else { 0 })
        })
        .collect()
}

fn owners(db: &Connection) -> Result<BTreeMap<String, u64>> {
    Ok(active_owners(&session_owners(db)?))
}

/// A later birth can add another actor. Only a durable tombstone can
/// retire a session named by the proof.
fn sessions_match(db: &Connection, expected: &BTreeMap<String, u64>) -> Result<bool> {
    let current = owners(db)?;
    if current.values().any(|&g| g == 0) {
        return Ok(false);
    }
    let mut deleted = db.prepare("SELECT EXISTS(SELECT 1 FROM deleted WHERE actor=?)")?;
    for (id, generation) in expected {
        if current.get(id) != Some(generation)
            && !deleted.query_row([format!("session:{id}")], |r| r.get::<_, bool>(0))?
        {
            return Ok(false);
        }
    }
    Ok(true)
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
    /// Current marks for comparison with the migration inventory.
    pub fn move_generations(&self) -> Result<BTreeMap<String, String>> {
        let db = database(&self.dir.join("home.sqlite3"))?;
        let tx = db.unchecked_transaction()?;
        generations(&tx, self.domains, &Marks::Compare)
    }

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
                    && matches!(self.main.symlink_metadata(), Err(e) if e.kind()==std::io::ErrorKind::NotFound)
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
                sessions_match: sessions_match(&tx, &record.sessions)?,
                pinned: !withdrawn && self.pin()? == Some(Pin::of(&record)?),
                floor: ledger_format::reader_floor(self.floor),
                reader,
                ledger_reader: ledger_format::required_reader(&tx)?
                    .context("missing ledger floor")?,
                epoch: epoch(&tx)?,
                recorded_epoch: recorded.context("missing epoch")?,
                files: files(self.dir, self.auth, &tx)?,
                moved: generations(&tx, self.domains, &Marks::Inspect)?,
                record,
            })
        };
        rules::decide(self.id, false, false, gather().ok().as_ref())
    }
}
