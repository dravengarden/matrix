//! The Machines and the tokens to enrol one in the Home ledger. Core writes them
//! itself. Both are together, so that a token is used in the commit that writes
//! its Machine.
//!
//! No type here has `Debug`: a token hash or a key must not reach a log. They are
//! serialized only for the digest of a choice, see `ledger_place::settle`.
use std::sync::Arc;

use anyhow::{Context as _, Result, bail, ensure};
use rusqlite::{OptionalExtension as _, Params, Row as Found, params};
use serde_json::Value;

use super::{MachineRecord, StableMachineRow};
use crate::{
    actor_ledger::{Connection, CoreTables, CoreTx},
    ledger_format,
    store::{
        StorageBackend, Store,
        ledger_place::{ConnectedReturn, Domain, Home, Place, Table},
        observed_sql as sql,
        sqlite::now_ms,
    },
};

mod settle;

pub(in crate::store) struct MachineTables;

impl CoreTables for MachineTables {
    const NAME: &'static str = "machines";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_machines_rows(
            id TEXT PRIMARY KEY,
            display_name TEXT NOT NULL,
            connection_mode TEXT NOT NULL CHECK(connection_mode IN ('local','outbound_wss')),
            platform TEXT NOT NULL,
            architecture TEXT NOT NULL,
            status TEXT NOT NULL
                CHECK(status IN ('online','reconnecting','offline','updating','degraded')),
            protocol_min INTEGER NOT NULL,
            protocol_max INTEGER NOT NULL,
            inventory TEXT NOT NULL CHECK(json_valid(inventory)),
            last_seen_at_ms INTEGER,
            created_at_ms INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL,
            public_key TEXT,
            enrolled_at_ms INTEGER,
            revoked_at_ms INTEGER,
            connection_epoch TEXT,
            reconnect_deadline_at_ms INTEGER,
            encryption_public_key TEXT
        ) STRICT;
        CREATE TABLE core_machines_tokens(
            token_hash TEXT PRIMARY KEY,
            machine_id TEXT NOT NULL UNIQUE,
            display_name TEXT NOT NULL,
            expires_at_ms INTEGER NOT NULL,
            used_at_ms INTEGER,
            created_at_ms INTEGER NOT NULL
        ) STRICT;
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_machines_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            entries INTEGER NOT NULL,
            at_ms INTEGER NOT NULL,
            -- Of the move that brought them. The mark in the main Store has the same.
            generation TEXT NOT NULL DEFAULT '',
            -- The last restore of this file that somebody has dealt with.
            restored INTEGER
        ) STRICT;
    "];
}

const COLUMNS: &str = "id,display_name,connection_mode,platform,architecture,status,\
     protocol_min,protocol_max,inventory,last_seen_at_ms,created_at_ms,updated_at_ms,\
     public_key,enrolled_at_ms,revoked_at_ms,connection_epoch,reconnect_deadline_at_ms,\
     encryption_public_key";
const TOKEN_COLUMNS: &str =
    "token_hash,machine_id,display_name,expires_at_ms,used_at_ms,created_at_ms";

#[derive(Clone, PartialEq, serde::Serialize, sqlx::FromRow)]
pub(in crate::store) struct Machine {
    id: String,
    display_name: String,
    connection_mode: String,
    platform: String,
    architecture: String,
    status: String,
    protocol_min: i64,
    protocol_max: i64,
    inventory: String,
    last_seen_at_ms: Option<i64>,
    created_at_ms: i64,
    updated_at_ms: i64,
    public_key: Option<String>,
    enrolled_at_ms: Option<i64>,
    revoked_at_ms: Option<i64>,
    connection_epoch: Option<String>,
    reconnect_deadline_at_ms: Option<i64>,
    encryption_public_key: Option<String>,
}

#[derive(Clone, PartialEq, serde::Serialize, sqlx::FromRow)]
pub(in crate::store) struct Token {
    #[sqlx(rename = "token_hash")]
    hash: String,
    machine_id: String,
    display_name: String,
    expires_at_ms: i64,
    used_at_ms: Option<i64>,
    created_at_ms: i64,
}

/// In the order in which they were first written. Lists show Machines of the same
/// name in it.
#[derive(Clone, PartialEq, serde::Serialize)]
pub(in crate::store) struct Rows {
    machines: Vec<Machine>,
    tokens: Vec<Token>,
}

type Tx<'a> = CoreTx<'a, MachineTables>;

fn all<T>(
    db: &Connection,
    query: &str,
    values: impl Params,
    row: impl FnMut(&Found<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut query = db.prepare_cached(query)?;
    let rows = query.query_map(values, row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn machine(row: &Found<'_>) -> rusqlite::Result<Machine> {
    Ok(Machine {
        id: row.get(0)?,
        display_name: row.get(1)?,
        connection_mode: row.get(2)?,
        platform: row.get(3)?,
        architecture: row.get(4)?,
        status: row.get(5)?,
        protocol_min: row.get(6)?,
        protocol_max: row.get(7)?,
        inventory: row.get(8)?,
        last_seen_at_ms: row.get(9)?,
        created_at_ms: row.get(10)?,
        updated_at_ms: row.get(11)?,
        public_key: row.get(12)?,
        enrolled_at_ms: row.get(13)?,
        revoked_at_ms: row.get(14)?,
        connection_epoch: row.get(15)?,
        reconnect_deadline_at_ms: row.get(16)?,
        encryption_public_key: row.get(17)?,
    })
}

impl ConnectedReturn for MachineTables {
    fn allowed(db: &Connection) -> Result<()> {
        ensure!(
            crate::store::ledger_place::says(db, "core_usage_moved")? != Some(true),
            "return Usage before Machines"
        );
        Ok(())
    }

    fn returning(main: &Rows, home: Rows) -> Result<Rows> {
        // A new enrolment can replace a revoked key. The old key cannot
        // become active again, and a spent token cannot become available.
        for old in main.machines.iter().filter(|m| m.revoked_at_ms.is_some()) {
            ensure!(
                home.machines.iter().any(|m| m.id == old.id
                    && (m.revoked_at_ms.is_some() || m.public_key != old.public_key)),
                "inconsistent Machine revocation"
            );
        }
        for used in main.tokens.iter().filter(|t| t.used_at_ms.is_some()) {
            ensure!(
                !home
                    .tokens
                    .iter()
                    .any(|t| t.hash == used.hash && t.used_at_ms.is_none()),
                "inconsistent enrolment receipt"
            );
        }
        Ok(home)
    }

    async fn collect(db: &mut sqlx::SqliteConnection) -> Result<Rows> {
        let machines = format!("SELECT {COLUMNS} FROM machines ORDER BY rowid");
        let tokens =
            format!("SELECT {TOKEN_COLUMNS} FROM machine_enrollment_tokens ORDER BY rowid");
        let rows = Rows {
            machines: sql::query_as(&machines).fetch_all(&mut *db).await?,
            tokens: sql::query_as(&tokens).fetch_all(&mut *db).await?,
        };
        Ok(rows)
    }

    async fn replace(db: &mut sqlx::SqliteConnection, rows: &Rows) -> Result<()> {
        // Preserve references to existing Machines and update every column.
        Table {
            name: "machines",
            key: &["id"],
            kept: &[],
            rows: rows
                .machines
                .iter()
                .map(serde_json::to_value)
                .collect::<Result<_, _>>()?,
        }
        .upsert(db)
        .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("returned machine rows")?;
        sql::query("DELETE FROM machine_enrollment_tokens")
            .execute(&mut *db)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("return tokens cleared")?;
        let insert = format!(
            "INSERT INTO machine_enrollment_tokens({TOKEN_COLUMNS}) VALUES($1,$2,$3,$4,$5,$6)"
        );
        for t in &rows.tokens {
            sql::query(&insert)
                .bind(&t.hash)
                .bind(&t.machine_id)
                .bind(&t.display_name)
                .bind(t.expires_at_ms)
                .bind(t.used_at_ms)
                .bind(t.created_at_ms)
                .execute(&mut *db)
                .await?;
            #[cfg(test)]
            crate::store::preferences::faults::hit("return token written")?;
        }
        Ok(())
    }
}

impl Store {
    /// Return enrolled Machines and enrolments from their connected Home.
    ///
    /// # Errors
    /// Refuse a dependent Usage collection or an unproven owner.
    pub async fn return_machines(&self) -> Result<()> {
        ensure!(
            self.mark("usage").await?.is_none(),
            "return Usage before Machines"
        );
        self.return_connected::<MachineTables>().await
    }
}

impl Domain for MachineTables {
    const FORMAT: u32 = ledger_format::MACHINES;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &FENCED;
    const COMMAND: &'static str = "matrix operator home-domains";
    const COPY_IN_DOUBT: bool = true;
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.machines
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("the ledger takes Machines only from SQLite")
        };
        // One transaction, so that a token and its Machine are of the same commit.
        let mut tx = sql::begin(&db.pool).await?;
        let rows = Self::collect(&mut tx).await?;
        sql::rollback(tx).await?;
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Rows> {
        let machines = format!("SELECT {COLUMNS} FROM core_machines_rows ORDER BY rowid");
        let tokens = format!("SELECT {TOKEN_COLUMNS} FROM core_machines_tokens ORDER BY rowid");
        let tokens = all(db, &tokens, [], |row| {
            Ok(Token {
                hash: row.get(0)?,
                machine_id: row.get(1)?,
                display_name: row.get(2)?,
                expires_at_ms: row.get(3)?,
                used_at_ms: row.get(4)?,
                created_at_ms: row.get(5)?,
            })
        })?;
        Ok(Rows {
            machines: all(db, &machines, [], machine)?,
            tokens,
        })
    }

    fn write(tx: &Tx<'_>, rows: &Rows, at_ms: i64) -> Result<()> {
        let mut insert = tx.prepare_cached(&format!(
            "INSERT INTO core_machines_rows({COLUMNS})
             VALUES(?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?,?)"
        ))?;
        for row in &rows.machines {
            insert.execute(params![
                row.id,
                row.display_name,
                row.connection_mode,
                row.platform,
                row.architecture,
                row.status,
                row.protocol_min,
                row.protocol_max,
                row.inventory,
                row.last_seen_at_ms,
                row.created_at_ms,
                row.updated_at_ms,
                row.public_key,
                row.enrolled_at_ms,
                row.revoked_at_ms,
                row.connection_epoch,
                row.reconnect_deadline_at_ms,
                row.encryption_public_key
            ])?;
        }
        let mut insert = tx.prepare_cached(&format!(
            "INSERT INTO core_machines_tokens({TOKEN_COLUMNS}) VALUES(?,?,?,?,?,?)"
        ))?;
        for row in &rows.tokens {
            insert.execute(params![
                row.hash,
                row.machine_id,
                row.display_name,
                row.expires_at_ms,
                row.used_at_ms,
                row.created_at_ms
            ])?;
        }
        tx.execute(
            "INSERT INTO core_machines_moved(singleton,entries,at_ms) VALUES(1,?,?)",
            params![rows.machines.len(), at_ms],
        )?;
        Ok(())
    }
}

/// A key of a Machine that is not revoked.
async fn key(home: &Arc<Home>, id: &str, column: &'static str) -> Result<Option<String>> {
    let id = id.to_owned();
    let query =
        format!("SELECT {column} FROM core_machines_rows WHERE id=? AND revoked_at_ms IS NULL");
    let key = home.read::<MachineTables, _>(move |db| {
        Ok(db.query_row(&query, [id], |row| row.get(0)).optional()?)
    });
    Ok(key.await?.flatten())
}

pub(super) async fn public_key(home: &Arc<Home>, id: &str) -> Result<Option<String>> {
    key(home, id, "public_key").await
}

pub(super) async fn encryption_public_key(home: &Arc<Home>, id: &str) -> Result<Option<String>> {
    key(home, id, "encryption_public_key").await
}

pub(super) async fn list(home: &Arc<Home>) -> Result<Vec<MachineRecord>> {
    let machines = home.read::<MachineTables, _>(|db| {
        let query = format!(
            "SELECT {COLUMNS} FROM core_machines_rows ORDER BY id='local' DESC,display_name,rowid"
        );
        all(db, &query, [], machine)
    });
    let machines = machines.await?.into_iter().map(|row| {
        Ok(MachineRecord {
            inventory: serde_json::from_str(&row.inventory).context("Machine inventory")?,
            id: row.id,
            display_name: row.display_name,
            connection_mode: row.connection_mode,
            platform: row.platform,
            architecture: row.architecture,
            status: row.status,
            last_seen_at_ms: row.last_seen_at_ms,
            revoked: row.revoked_at_ms.is_some(),
            fingerprint: row
                .public_key
                .as_deref()
                .and_then(|key| crate::machine_auth::fingerprint(key).ok()),
        })
    });
    machines.collect()
}

pub(super) async fn is_current(home: &Arc<Home>, id: &str, epoch: &str) -> Result<bool> {
    let (id, epoch) = (id.to_owned(), epoch.to_owned());
    home.read::<MachineTables, _>(move |db| {
        Ok(db.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_machines_rows
                 WHERE id=? AND connection_epoch=? AND revoked_at_ms IS NULL)",
            [id, epoch],
            |row| row.get(0),
        )?)
    })
    .await
}

pub(super) async fn inventory(home: &Arc<Home>, id: &str) -> Result<Option<Value>> {
    let id = id.to_owned();
    let text: Option<String> = home
        .read::<MachineTables, _>(move |db| {
            let query = "SELECT inventory FROM core_machines_rows WHERE id=?";
            Ok(db.query_row(query, [id], |row| row.get(0)).optional()?)
        })
        .await?;
    text.map(|text| serde_json::from_str(&text).context("Machine inventory"))
        .transpose()
}

pub(super) async fn card_keys(home: &Arc<Home>, enrolled: bool) -> Result<Vec<(String, String)>> {
    home.read::<MachineTables, _>(move |db| {
        all(
            db,
            "SELECT id,(SELECT json_group_array(json_extract(w.value,'$.id'))
                 FROM json_each(inventory,'$.workspaces') w)
             FROM core_machines_rows
             WHERE revoked_at_ms IS NULL AND (NOT ? OR public_key IS NOT NULL) LIMIT 301",
            [enrolled],
            |row| Ok((row.get(0)?, row.get(1)?)),
        )
    })
    .await
}

pub(super) async fn stable_rows(home: &Arc<Home>) -> Result<Vec<StableMachineRow>> {
    home.read::<MachineTables, _>(|db| {
        all(
            db,
            "SELECT id,COALESCE(public_key,''),platform,architecture,connection_mode
             FROM core_machines_rows WHERE revoked_at_ms IS NULL ORDER BY id",
            [],
            |row| {
                Ok((
                    row.get(0)?,
                    row.get(1)?,
                    row.get(2)?,
                    row.get(3)?,
                    row.get(4)?,
                ))
            },
        )
    })
    .await
}

/// What a connection reports about its Machine.
pub(super) struct Connected<'a> {
    pub(super) id: &'a str,
    pub(super) signing_key: &'a str,
    pub(super) epoch: &'a str,
    pub(super) platform: &'a str,
    pub(super) architecture: &'a str,
    pub(super) mode: &'a str,
    pub(super) inventory: &'a Value,
}

pub(super) async fn connected(home: &Arc<Home>, new: Connected<'_>) -> Result<()> {
    let texts = [
        new.epoch,
        new.platform,
        new.architecture,
        new.mode,
        &new.inventory.to_string(),
        new.id,
        new.signing_key,
    ]
    .map(ToOwned::to_owned);
    home.write::<MachineTables, _>(move |tx| {
        let [epoch, platform, architecture, mode, inventory, id, key] = texts;
        let now = now_ms();
        let changed = tx.execute(
            "UPDATE core_machines_rows SET connection_epoch=?,platform=?,architecture=?,
                    connection_mode=?,status='online',inventory=?,last_seen_at_ms=?,
                    reconnect_deadline_at_ms=NULL,updated_at_ms=?
             WHERE id=? AND revoked_at_ms IS NULL AND public_key=?",
            params![
                epoch,
                platform,
                architecture,
                mode,
                inventory,
                now,
                now,
                id,
                key
            ],
        )?;
        ensure!(changed == 1, "Machine was revoked during authentication");
        Ok(())
    })
    .await
}

pub(super) async fn seen(
    home: &Arc<Home>,
    id: &str,
    epoch: &str,
    inventory: Option<&Value>,
) -> Result<bool> {
    let (id, epoch) = (id.to_owned(), epoch.to_owned());
    let inventory = inventory.map(ToString::to_string);
    home.write::<MachineTables, _>(move |tx| {
        let now = now_ms();
        let changed = tx.execute(
            "UPDATE core_machines_rows SET status='online',last_seen_at_ms=?,
                    inventory=COALESCE(?,inventory),reconnect_deadline_at_ms=NULL,updated_at_ms=?
             WHERE id=? AND connection_epoch=? AND revoked_at_ms IS NULL",
            params![now, inventory, now, id, epoch],
        )?;
        Ok(changed == 1)
    })
    .await
}

pub(super) async fn disconnected(
    home: &Arc<Home>,
    id: &str,
    epoch: &str,
    grace_seconds: i32,
) -> Result<()> {
    let (id, epoch) = (id.to_owned(), epoch.to_owned());
    home.write::<MachineTables, _>(move |tx| {
        let now = now_ms();
        let deadline = now.saturating_add(i64::from(grace_seconds) * 1_000);
        tx.execute(
            "UPDATE core_machines_rows SET status='reconnecting',connection_epoch=NULL,
                    reconnect_deadline_at_ms=?,updated_at_ms=?
             WHERE id=? AND connection_epoch=? AND revoked_at_ms IS NULL",
            params![deadline, now, id, epoch],
        )?;
        Ok(())
    })
    .await
}

pub(super) async fn expire_reconnects(home: &Arc<Home>) -> Result<u64> {
    home.write::<MachineTables, _>(|tx| {
        let now = now_ms();
        let expired = tx.execute(
            "UPDATE core_machines_rows SET status='offline',reconnect_deadline_at_ms=NULL,
                    updated_at_ms=?
             WHERE status='reconnecting' AND reconnect_deadline_at_ms<=?
                   AND connection_epoch IS NULL AND revoked_at_ms IS NULL",
            params![now, now],
        )?;
        Ok(u64::try_from(expired)?)
    })
    .await
}

/// Store the hash of a new token. One of before for the same Machine ends.
pub(super) async fn enrollment(
    home: &Arc<Home>,
    machine_id: &str,
    display_name: &str,
    ttl_seconds: i64,
    token_hash: String,
) -> Result<()> {
    let (id, name) = (machine_id.to_owned(), display_name.trim().to_owned());
    home.write::<MachineTables, _>(move |tx| {
        let active: bool = tx.query_row(
            "SELECT EXISTS(SELECT 1 FROM core_machines_rows
                 WHERE id=? AND public_key IS NOT NULL AND revoked_at_ms IS NULL)",
            [&id],
            |row| row.get(0),
        )?;
        ensure!(
            !active,
            "Machine already has an active identity; revoke it before re-enrollment"
        );
        let now = now_ms();
        let expires = now
            .checked_add(ttl_seconds.saturating_mul(1_000))
            .context("Machine enrollment expiry overflow")?;
        tx.execute(
            "INSERT INTO core_machines_tokens
                 (token_hash,machine_id,display_name,expires_at_ms,created_at_ms)
             VALUES(?,?,?,?,?)
             ON CONFLICT(machine_id) DO UPDATE SET token_hash=excluded.token_hash,
                 display_name=excluded.display_name,expires_at_ms=excluded.expires_at_ms,
                 used_at_ms=NULL,created_at_ms=excluded.created_at_ms",
            params![token_hash, id, name, expires, now],
        )?;
        Ok(())
    })
    .await
}

/// Use the token and write its Machine in one commit. Returns ID and name.
pub(super) async fn enrol(
    home: &Arc<Home>,
    token_hash: String,
    public_key: &str,
    encryption_public_key: &str,
) -> Result<(String, String)> {
    let keys = [public_key, encryption_public_key].map(ToOwned::to_owned);
    home.write::<MachineTables, _>(move |tx| {
        let now = now_ms();
        let used: Option<(String, String)> = tx
            .query_row(
                "UPDATE core_machines_tokens SET used_at_ms=?
                 WHERE token_hash=? AND used_at_ms IS NULL AND expires_at_ms>?
                 RETURNING machine_id,display_name",
                params![now, token_hash, now],
                |row| Ok((row.get(0)?, row.get(1)?)),
            )
            .optional()?;
        let (id, name) = used.context("invalid, expired, or already used enrollment token")?;
        let [public_key, encryption_public_key] = keys;
        let written = tx.execute(
            "INSERT INTO core_machines_rows
                 (id,display_name,connection_mode,platform,architecture,status,protocol_min,
                  protocol_max,inventory,created_at_ms,updated_at_ms,public_key,
                  encryption_public_key,enrolled_at_ms)
             VALUES(?1,?2,'outbound_wss','unknown','unknown','offline',1,1,'[]',?5,?5,?3,?4,?5)
             ON CONFLICT(id) DO UPDATE SET display_name=excluded.display_name,
                 connection_mode='outbound_wss',public_key=excluded.public_key,
                 encryption_public_key=excluded.encryption_public_key,
                 enrolled_at_ms=?5,revoked_at_ms=NULL,status='offline',
                 connection_epoch=NULL,reconnect_deadline_at_ms=NULL,updated_at_ms=?5
             WHERE core_machines_rows.public_key IS NULL
                 OR (core_machines_rows.revoked_at_ms IS NOT NULL
                     AND core_machines_rows.public_key IS NOT excluded.public_key)",
            params![id, name, public_key, encryption_public_key, now],
        )?;
        ensure!(
            written == 1,
            "Machine already has this identity or an active identity"
        );
        Ok((id, name))
    })
    .await
}

pub(super) async fn cancel(home: &Arc<Home>, token_hash: String) -> Result<()> {
    home.write::<MachineTables, _>(move |tx| {
        tx.execute(
            "DELETE FROM core_machines_tokens WHERE token_hash=? AND used_at_ms IS NULL",
            [token_hash],
        )?;
        Ok(())
    })
    .await
}

pub(super) async fn bind_encryption_key(
    home: &Arc<Home>,
    id: &str,
    signing_key: &str,
    encryption_key: &str,
) -> Result<()> {
    let texts = [id, signing_key, encryption_key].map(ToOwned::to_owned);
    home.write::<MachineTables, _>(move |tx| {
        let [id, signing_key, encryption_key] = texts;
        let bound = tx.execute(
            "UPDATE core_machines_rows SET encryption_public_key=?2,updated_at_ms=?3
             WHERE id=?1 AND revoked_at_ms IS NULL AND public_key=?4
                 AND (encryption_public_key IS NULL OR encryption_public_key=?2)",
            params![id, encryption_key, now_ms(), signing_key],
        )?;
        ensure!(
            bound == 1,
            "Machine encryption public key changed; revoke and re-enroll the Machine"
        );
        Ok(())
    })
    .await
}

/// End the identity and its connection, and remove its token, in one commit.
pub(super) async fn revoke(home: &Arc<Home>, id: &str) -> Result<()> {
    let id = id.to_owned();
    home.write::<MachineTables, _>(move |tx| {
        let revoked = tx.execute(
            "UPDATE core_machines_rows SET revoked_at_ms=?2,status='offline',
                    connection_epoch=NULL,reconnect_deadline_at_ms=NULL,updated_at_ms=?2
             WHERE id=?1 AND public_key IS NOT NULL AND revoked_at_ms IS NULL",
            params![id, now_ms()],
        )?;
        ensure!(revoked == 1, "unknown or already revoked Machine");
        tx.execute("DELETE FROM core_machines_tokens WHERE machine_id=?", [id])?;
        Ok(())
    })
    .await
}

/// The tables of the main Store that nobody changes once the Machines have left.
const FENCED: [&str; 2] = ["machines", "machine_enrollment_tokens"];

/// Everything that a release needs to serve Machines from the ledger. No start
/// calls it yet, and no release can move them: other domains still lock and read
/// the rows of the main Store in their own transactions.
#[cfg(test)]
impl Store {
    pub(super) async fn locate_machines(
        &self,
        home: Option<std::path::PathBuf>,
        floor: Option<&std::path::Path>,
    ) -> Result<()> {
        self.locate_new_domain::<MachineTables>(home, floor).await
    }

    pub(super) async fn connect_machines(
        &self,
        ledger: &crate::actor_ledger::Ledger,
    ) -> Result<()> {
        self.connect_domain::<MachineTables>(ledger).await
    }

    pub(super) async fn machines_place(&self) -> crate::store::DomainPlace {
        self.place_of::<MachineTables>().await
    }

    /// The move of a later release. From its mark on, the main Store refuses every
    /// change of the old rows, also by another process or in the transaction of
    /// another domain. So nobody enrols, revokes or locks a Machine there.
    pub(in crate::store) async fn move_machines(
        &self,
        home: &std::path::Path,
        ledger: &crate::actor_ledger::Ledger,
        floor: &std::path::Path,
    ) -> Result<()> {
        const WRITES: &[u32] = &[ledger_format::MACHINES];
        crate::store::ledger_place::may_move::<MachineTables>(floor, WRITES)?;
        self.fence_moved::<MachineTables>(&FENCED, &["INSERT", "UPDATE", "DELETE"])
            .await?;
        self.move_domain::<MachineTables>(home, ledger, floor, WRITES)
            .await
    }
}
