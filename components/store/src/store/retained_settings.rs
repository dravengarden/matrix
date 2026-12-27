//! Offline transfer of the Controller settings that have no other owner.
//! A single snapshot contains every defaults triple and its CAS revisions.
//! Startup, scheduling, logout dispatch and Portolan capture do not call this.
use std::{collections::BTreeMap, path::Path};

use anyhow::{Context as _, Result, ensure};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger},
    ledger_format,
    model::settings_keys::{
        PROVIDER_ACCOUNT_LOGOUT_PREFIX as LOGOUT, PROVIDER_UPDATE_FAILURE_PREFIX as FAILURE,
        SESSION_DORMANT_SINCE as DORMANT, TRANSCRIPT_ANCHORS_CALLS_SINCE as SINCE,
    },
    store::{
        DomainPlace, Keep, Store,
        creation_receipts::home as transfer,
        ledger_place::{Domain, Place, Return, Settle, write_copy},
        observed_sql as sql,
    },
};

#[cfg(test)]
mod tests;

pub(super) struct Tables;

// One allowlist for the snapshot, both halves of a key rename and the way back.
// Literal underscores matter. In particular no session override belongs here.
macro_rules! owned {
    ($key:literal) => {
        concat!(
            $key,
            " GLOB 'agent_tools:*' OR ",
            $key,
            " GLOB 'agent_review_effort:*' OR ",
            $key,
            " GLOB 'agent_turn_budget:*' OR ",
            $key,
            " GLOB 'provider_account_logout:*' OR ",
            $key,
            " GLOB 'provider_update_failure:*' OR ",
            $key,
            " IN ('session_dormant_since','transcript_anchors.calls_since_admission')"
        )
    };
}

mod logout;
mod recovery;

impl CoreTables for Tables {
    const NAME: &'static str = "retained";
    const STEPS: &'static [&'static str] = &[concat!(
        "CREATE TABLE core_retained_settings(
           key TEXT PRIMARY KEY CHECK(",
        owned!("key"),
        "),
           value TEXT NOT NULL CHECK(json_valid(value)),
           revision INTEGER NOT NULL, updated_at_ms INTEGER NOT NULL
         ) STRICT;
         CREATE TABLE core_retained_moved(
           singleton INTEGER PRIMARY KEY CHECK(singleton=1),
           generation TEXT NOT NULL DEFAULT '', at_ms INTEGER NOT NULL, restored INTEGER
         ) STRICT;
         CREATE TABLE core_retained_returned(
           singleton INTEGER PRIMARY KEY CHECK(singleton=1), generation TEXT NOT NULL
         ) STRICT;"
    )];
}

// Keep SQLite's original JSON spelling, revision and update time.
type Row = (String, String, i64, i64);
type Rows = Vec<Row>;

impl Domain for Tables {
    const FORMAT: u32 = ledger_format::RETAINED_SETTINGS;
    const REPEATS: bool = true;
    const COPY_IN_DOUBT: bool = true;
    const GUARDED: &'static [&'static str] = &["settings"];
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.retained
    }

    fn guard_rows(change: &str) -> Option<&'static str> {
        Some(match change {
            "INSERT" => owned!("NEW.key"),
            "DELETE" => owned!("OLD.key"),
            _ => concat!(owned!("OLD.key"), " OR ", owned!("NEW.key")),
        })
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let db = store.sqlite();
        Ok(sql::query_as(concat!(
            "SELECT key,value,revision,updated_at_ms FROM settings WHERE ",
            owned!("key"),
            " ORDER BY key"
        ))
        .fetch_all(&db.pool)
        .await?)
    }

    fn read(db: &Connection) -> Result<Rows> {
        let mut query = db.prepare(
            "SELECT key,value,revision,updated_at_ms FROM core_retained_settings ORDER BY key",
        )?;
        Ok(query
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get(2)?, r.get(3)?)))?
            .collect::<rusqlite::Result<_>>()?)
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &Rows, now: i64) -> Result<()> {
        logout::check(rows, None)?;
        let mut put = tx.prepare("INSERT INTO core_retained_settings VALUES(?,?,?,?)")?;
        for (key, value, revision, at) in rows {
            put.execute(params![key, value, revision, at])?;
        }
        tx.execute(
            "INSERT INTO core_retained_moved(singleton,at_ms) VALUES(1,?)",
            [now],
        )?;
        Ok(())
    }
}

/// Locate before any offline read, move or return. No live startup caller.
///
/// # Errors
/// The Main and Home generations or their return receipts disagree.
pub async fn locate(store: &Store, home: &Path, ledger: &Ledger) -> Result<DomainPlace> {
    transfer::locate::<Tables>(store, home, ledger).await
}

/// # Errors
/// The rollback release must know this format. Only tests supply that release.
pub async fn move_home(store: &Store, home: &Path, ledger: &Ledger, floor: &Path) -> Result<()> {
    let writes = store.moved.writes();
    ensure!(
        writes.contains(&Tables::FORMAT) && ledger_format::reader_floor(floor) >= Tables::FORMAT,
        "rollback_release_unverified"
    );
    locate(store, home, ledger).await?;
    // Never let an old release infer the historical boundary from later calls.
    let before = snapshot(store).await?;
    logout::check(&before, None)?;
    decode_rows(before)?.cutoff()?;
    store
        .move_domain::<Tables>(home, ledger, floor, writes)
        .await
}

/// # Errors
/// A stale ledger, unverified copy or incomplete handback refuses.
pub async fn return_main(store: &Store) -> Result<()> {
    let ledger = Tables::place(store)
        .opened()
        .context("Home not connected")?;
    transfer::back::<Tables>(store, &ledger).await
}

/// # Errors
/// The two snapshots could not be inspected.
pub async fn doubt(store: &Store) -> Result<Option<Value>> {
    store.doubt::<Tables>(&()).await
}

/// # Errors
/// The choice must match the exact files shown to the person.
pub async fn settle(store: &Store, keep: Keep, accept: &str) -> Result<()> {
    transfer::settle::choose::<Tables>(store, keep, accept).await
}

/// Read all three defaults and their revisions in one snapshot.
async fn snapshot(store: &Store) -> Result<Rows> {
    let stay = store.stay::<Tables>().await?;
    match stay.home() {
        Some(home) => home.read::<Tables, _>(Tables::read).await,
        None => Tables::read_main(store).await,
    }
}

/// A snapshot is held by the caller, never used to authorize a new logout.
pub struct Settings {
    rows: BTreeMap<String, (Value, i64)>,
}

/// # Errors
/// Refuse unreadable values and uncertain ownership.
pub async fn read(store: &Store) -> Result<Settings> {
    decode_rows(snapshot(store).await?)
}

fn decode_rows(snapshot: Rows) -> Result<Settings> {
    let mut rows = BTreeMap::new();
    for (key, text, revision, _) in snapshot {
        let value = if key.starts_with(LOGOUT) {
            recovery::read_logout(&text)?
        } else {
            serde_json::from_str(&text)?
        };
        rows.insert(key, (value, revision));
    }
    Ok(Settings { rows })
}

impl Settings {
    /// The existing Portolan revision is one compare of three slots, including absent slots.
    #[must_use]
    pub fn defaults(&self, agent: &str) -> [(Value, i64); 3] {
        super::portolan::defaults::keys(agent)
            .map(|key| self.rows.get(&key).cloned().unwrap_or((Value::Null, 0)))
    }

    #[must_use]
    pub fn logout(&self, account: &str) -> Option<&Value> {
        self.rows
            .get(&format!("{LOGOUT}{account}"))
            .map(|row| &row.0)
    }

    #[must_use]
    pub fn failed_at(&self, machine: &str, provider: &str, digest: &str) -> Option<i64> {
        self.rows
            .get(&format!("{FAILURE}{machine}:{provider}:{digest}"))?
            .0
            .as_i64()
    }

    /// # Errors
    /// Damaged clocks cannot be replaced with the time of this start.
    pub fn dormancy(&self) -> Result<BTreeMap<String, i64>> {
        self.rows.get(DORMANT).map_or_else(
            || Ok(BTreeMap::new()),
            |row| Ok(serde_json::from_value(row.0.clone())?),
        )
    }

    /// # Errors
    /// No historical boundary is inferred from today's calls.
    pub fn cutoff(&self) -> Result<i64> {
        self.rows
            .get(SINCE)
            .and_then(|row| row.0.as_i64())
            .filter(|n| *n >= 0)
            .context("no verified historical transcript cutoff")
    }
}
