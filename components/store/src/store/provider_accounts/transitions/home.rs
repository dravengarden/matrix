//! What a sign-in leaves behind for later: the moves of a Session to another sign-in
//! with their stop evidence, and the logouts asked of the Machines. No start looks for
//! them in the ledger yet, and no release moves them.
//!
//! They are a domain of their own, because the registry of the accounts has no tables in
//! the ledger yet. A step of a transition commits with the registry, its sign-in and the
//! row of the Session, so once these rows are in the ledger each step is refused until
//! all of those are there too. An unfinished one stays as it is, with its stop.
use std::sync::Arc;

use anyhow::{Context as _, Result, bail};
use rusqlite::{Connection, OptionalExtension as _, Params, Row, params};
use serde_json::json;

use crate::{
    actor_ledger::{CoreTables, CoreTx},
    ledger_format,
    model::settings_keys::PROVIDER_ACCOUNT_LOGOUT_PREFIX as LOGOUT,
    store::{
        StorageBackend, Store,
        ledger_place::{Back, Domain, Home, MARKS, Place, Table},
        observed_sql as sql,
    },
};

mod settle;
#[cfg(test)]
mod tests;

pub(in crate::store) struct SignInTables;

impl CoreTables for SignInTables {
    const NAME: &'static str = "sign_ins";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_sign_ins_transitions(
            owner_user_id TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            session_id TEXT NOT NULL,
            value TEXT NOT NULL,
            finished INTEGER NOT NULL CHECK(finished IN (0,1)),
            PRIMARY KEY(owner_user_id,operation_id)
        ) STRICT, WITHOUT ROWID;
        CREATE UNIQUE INDEX core_sign_ins_active
            ON core_sign_ins_transitions(session_id) WHERE NOT finished;
        CREATE TABLE core_sign_ins_stops(
            owner_user_id TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(owner_user_id,operation_id),
            FOREIGN KEY(owner_user_id,operation_id)
                REFERENCES core_sign_ins_transitions(owner_user_id,operation_id)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_sign_ins_commits(
            owner_user_id TEXT NOT NULL,
            operation_id TEXT NOT NULL,
            value TEXT NOT NULL,
            PRIMARY KEY(owner_user_id,operation_id),
            FOREIGN KEY(owner_user_id,operation_id)
                REFERENCES core_sign_ins_transitions(owner_user_id,operation_id)
        ) STRICT, WITHOUT ROWID;
        CREATE TABLE core_sign_ins_logouts(
            key TEXT PRIMARY KEY CHECK(key GLOB 'provider_account_logout:*'),
            value TEXT NOT NULL,
            revision INTEGER NOT NULL,
            updated_at_ms INTEGER NOT NULL
        ) STRICT, WITHOUT ROWID;
        -- Present once this ledger, and not the main Store, has them.
        CREATE TABLE core_sign_ins_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            generation TEXT NOT NULL DEFAULT ''
        ) STRICT;
    "];
}

/// Owner, operation, Session, intent, finished.
type Transition = (String, String, String, String, bool);
/// Owner, operation, value: the evidence of a stop, or the commit of a binding.
type Step = (String, String, String);
/// Key and value as in `settings`, revision, time.
type Logout = (String, String, i64, i64);

/// As stored. The values are shown to nobody.
#[derive(Clone, PartialEq, serde::Serialize)]
pub(in crate::store) struct Rows {
    transitions: Vec<Transition>,
    stops: Vec<Step>,
    commits: Vec<Step>,
    logouts: Vec<Logout>,
}

type Tx<'a> = CoreTx<'a, SignInTables>;

const GUARDED: [&str; 3] = [
    "provider_session_transitions",
    "provider_session_transition_stops",
    "provider_session_transition_commits",
];

fn all<T>(
    db: &Connection,
    query: &str,
    row: impl FnMut(&Row<'_>) -> rusqlite::Result<T>,
) -> Result<Vec<T>> {
    let mut query = db.prepare(query)?;
    let rows = query.query_map([], row)?;
    Ok(rows.collect::<Result<_, _>>()?)
}

fn one<T: rusqlite::types::FromSql>(
    db: &Connection,
    query: &str,
    values: impl Params,
) -> Result<Option<T>> {
    Ok(db.query_row(query, values, |row| row.get(0)).optional()?)
}

impl Domain for SignInTables {
    const FORMAT: u32 = ledger_format::SIGN_INS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &GUARDED;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = Rows;

    fn place(store: &Store) -> &Place<Self> {
        &store.moved.sign_ins
    }

    async fn read_main(store: &Store) -> Result<Rows> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            bail!("the ledger takes sign-ins only from SQLite")
        };
        let mut tx = sql::begin(&db.pool).await?;
        let transitions = "SELECT owner_user_id,operation_id,session_id,value,finished \
             FROM provider_session_transitions ORDER BY owner_user_id,operation_id";
        let step = |table| {
            format!(
                "SELECT owner_user_id,operation_id,value FROM {table} \
                 ORDER BY owner_user_id,operation_id"
            )
        };
        let logouts = "SELECT key,CAST(value AS TEXT),revision,updated_at_ms FROM settings \
             WHERE substr(key,1,length($1))=$1 ORDER BY key";
        let rows = Rows {
            transitions: sql::query_as(transitions).fetch_all(&mut *tx).await?,
            stops: sql::query_as(&step(GUARDED[1])).fetch_all(&mut *tx).await?,
            commits: sql::query_as(&step(GUARDED[2])).fetch_all(&mut *tx).await?,
            logouts: sql::query_as(logouts)
                .bind(LOGOUT)
                .fetch_all(&mut *tx)
                .await?,
        };
        sql::rollback(tx).await?;
        Ok(rows)
    }

    fn read(db: &Connection) -> Result<Rows> {
        let step = |table| {
            format!(
                "SELECT owner_user_id,operation_id,value FROM core_sign_ins_{table} \
                 ORDER BY owner_user_id,operation_id"
            )
        };
        Ok(Rows {
            transitions: all(
                db,
                "SELECT owner_user_id,operation_id,session_id,value,finished \
                 FROM core_sign_ins_transitions ORDER BY owner_user_id,operation_id",
                |row| row.try_into(),
            )?,
            stops: all(db, &step("stops"), |row| row.try_into())?,
            commits: all(db, &step("commits"), |row| row.try_into())?,
            logouts: all(
                db,
                "SELECT key,value,revision,updated_at_ms FROM core_sign_ins_logouts ORDER BY key",
                |row| row.try_into(),
            )?,
        })
    }

    fn write(tx: &Tx<'_>, rows: &Rows, at_ms: i64) -> Result<()> {
        for row in &rows.transitions {
            tx.execute(
                "INSERT INTO core_sign_ins_transitions VALUES(?,?,?,?,?)",
                params![row.0, row.1, row.2, row.3, row.4],
            )?;
        }
        for (table, steps) in [("stops", &rows.stops), ("commits", &rows.commits)] {
            let insert = format!("INSERT INTO core_sign_ins_{table} VALUES(?,?,?)");
            for row in steps {
                tx.execute(&insert, params![row.0, row.1, row.2])?;
            }
        }
        for row in &rows.logouts {
            tx.execute(
                "INSERT INTO core_sign_ins_logouts VALUES(?,?,?,?)",
                params![row.0, row.1, row.2, row.3],
            )?;
        }
        let moved = "INSERT INTO core_sign_ins_moved(singleton,at_ms) VALUES(1,?)";
        tx.execute(moved, [at_ms])?;
        Ok(())
    }
}

/// The rows as the main Store has them, those first that others refer to.
fn tables(rows: &Rows) -> Vec<Table> {
    let step = |name, rows: &[Step]| Table {
        name,
        key: &["owner_user_id", "operation_id"],
        kept: &[],
        rows: rows
            .iter()
            .map(|row| json!({"owner_user_id": row.0, "operation_id": row.1, "value": row.2}))
            .collect(),
    };
    let transitions = rows.transitions.iter().map(|row| {
        json!({"owner_user_id": row.0, "operation_id": row.1, "session_id": row.2,
            "value": row.3, "finished": row.4})
    });
    let logouts = rows.logouts.iter().map(
        |row| json!({"key": row.0, "value": row.1, "revision": row.2, "updated_at_ms": row.3}),
    );
    vec![
        Table {
            name: GUARDED[0],
            key: &["owner_user_id", "operation_id"],
            kept: &[],
            rows: transitions.collect(),
        },
        step(GUARDED[1], &rows.stops),
        step(GUARDED[2], &rows.commits),
        Table {
            name: "settings",
            key: &["key"],
            kept: &[],
            rows: logouts.collect(),
        },
    ]
}

impl Back for SignInTables {
    /// None of these rows is ever removed.
    const PERMANENT_KEYS: bool = true;
    const TABLES: &'static [&'static str] = &[
        "core_sign_ins_stops",
        "core_sign_ins_commits",
        "core_sign_ins_transitions",
        "core_sign_ins_logouts",
        "core_sign_ins_moved",
    ];

    fn for_main(db: &Connection) -> Result<Rows> {
        Self::read(db)
    }

    fn tables(rows: &Rows) -> Result<Vec<Table>> {
        Ok(tables(rows))
    }
}

pub(super) const STAGE: &str = "SELECT CASE WHEN t.finished THEN 'completed' \
    WHEN EXISTS(SELECT 1 FROM core_sign_ins_commits c \
        WHERE c.owner_user_id=t.owner_user_id AND c.operation_id=t.operation_id) \
    THEN 'binding_committed' \
    WHEN EXISTS(SELECT 1 FROM core_sign_ins_stops s \
        WHERE s.owner_user_id=t.owner_user_id AND s.operation_id=t.operation_id) \
    THEN 'stop_confirmed' ELSE 'planned' END \
    FROM core_sign_ins_transitions t WHERE t.owner_user_id=? AND t.operation_id=?";
pub(super) const FINISHED: &str = "SELECT finished FROM core_sign_ins_transitions \
    WHERE owner_user_id=? AND operation_id=?";
pub(super) const INTENT: &str = "SELECT value FROM core_sign_ins_transitions \
    WHERE owner_user_id=? AND operation_id=?";
pub(super) const STOP: &str = "SELECT value FROM core_sign_ins_stops \
    WHERE owner_user_id=? AND operation_id=?";
pub(super) const COMMIT: &str = "SELECT value FROM core_sign_ins_commits \
    WHERE owner_user_id=? AND operation_id=?";

/// The first column of one operation.
pub(super) async fn of_operation<T>(
    home: &Arc<Home>,
    query: &'static str,
    owner: &str,
    operation: &str,
) -> Result<Option<T>>
where
    T: rusqlite::types::FromSql + Send + 'static,
{
    let values = [owner, operation].map(ToOwned::to_owned);
    home.read::<SignInTables, _>(move |db| one(db, query, values))
        .await
}

impl Store {
    /// Store the logout asked of an account. Nothing may be asked of a Machine before.
    ///
    /// # Errors
    /// When it is not stored, also if nobody can say where the logouts are.
    pub async fn put_account_logout(
        &self,
        account: &str,
        record: &serde_json::Value,
    ) -> Result<()> {
        let key = format!("{LOGOUT}{account}");
        let stay = self.stay::<SignInTables>().await?;
        let Some(home) = stay.home() else {
            return self.put_setting(&key, record).await;
        };
        let value = record.to_string();
        let now = chrono::Utc::now().timestamp_millis();
        home.write::<SignInTables, _>(move |tx| {
            tx.execute(
                "INSERT INTO core_sign_ins_logouts VALUES(?1,?2,1,?3)
                 ON CONFLICT(key) DO UPDATE SET revision=revision+1,value=excluded.value,
                     updated_at_ms=excluded.updated_at_ms",
                params![key, value, now],
            )?;
            Ok(())
        })
        .await
        .context("store the logout of an account")
    }

    /// Put the logouts of the ledger in the place of the old ones in `settings`. Without
    /// the ledger there are none: a logout that nobody can store is not asked for either.
    pub(in crate::store) async fn with_logouts(
        &self,
        mut settings: Vec<(String, serde_json::Value)>,
    ) -> Vec<(String, serde_json::Value)> {
        let logouts = match self.stay::<SignInTables>().await {
            Ok(stay) => {
                let Some(home) = stay.home() else {
                    return settings;
                };
                let read = home.read::<SignInTables, _>(|db| {
                    let rows = SignInTables::read(db)?.logouts.into_iter();
                    rows.map(|row| Ok((row.0, serde_json::from_str(&row.1)?)))
                        .collect::<Result<Vec<_>>>()
                });
                read.await
            }
            Err(error) => Err(error),
        };
        settings.retain(|(key, _)| !key.starts_with(LOGOUT));
        match logouts {
            Ok(logouts) => settings.extend(logouts),
            Err(error) => tracing::error!(error = %format!("{error:#}"), "no logout is known"),
        }
        settings
    }
}

/// The keys of the logouts in `settings`, like `GUARDED`: without a mark they change
/// nothing.
async fn fence_logouts(store: &Store) -> Result<()> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        bail!("only a SQLite Store has a ledger")
    };
    let of = |row: &str| format!("{row}.key GLOB '{LOGOUT}*'");
    for (change, when) in [
        ("INSERT", of("NEW")),
        ("DELETE", of("OLD")),
        ("UPDATE", format!("{} OR {}", of("OLD"), of("NEW"))),
    ] {
        sql::query(&format!(
            "CREATE TRIGGER IF NOT EXISTS settings_sign_ins_moved_{} BEFORE {change} ON settings \
             WHEN ({when}) AND EXISTS(SELECT 1 FROM agent_api_operations \
                 WHERE owner_user_id='{MARKS}' AND parent_session_id='' \
                 AND operation_id='{}') \
             BEGIN SELECT RAISE(ABORT,'sign_ins have moved to the Home ledger'); END",
            change.to_lowercase(),
            SignInTables::NAME,
        ))
        .execute(&db.pool)
        .await?;
    }
    Ok(())
}

/// Everything that a release needs to serve them from the ledger. No start calls it yet,
/// and no release can move them.
#[cfg(any(test, feature = "test-support"))]
impl Store {
    /// Before anything reads a logout.
    ///
    /// # Errors
    /// When the main Store cannot be read.
    pub async fn locate_sign_ins(&self, home: Option<std::path::PathBuf>) -> Result<()> {
        // First, because a main Store from before the move has none.
        fence_logouts(self).await?;
        self.locate_domain::<SignInTables>(home).await
    }

    /// # Errors
    /// When the ledger cannot be read or extended.
    pub async fn connect_sign_ins(&self, ledger: &crate::actor_ledger::Ledger) -> Result<()> {
        self.connect_domain::<SignInTables>(ledger).await
    }

    /// The move of a later release.
    ///
    /// # Errors
    /// `rollback_release_unverified` while the host may activate a release that cannot
    /// read the format, and when the move failed.
    pub async fn move_sign_ins(
        &self,
        home: &std::path::Path,
        ledger: &crate::actor_ledger::Ledger,
        floor: &std::path::Path,
    ) -> Result<()> {
        const WRITES: &[u32] = &[ledger_format::SIGN_INS];
        crate::store::ledger_place::may_move::<SignInTables>(floor, WRITES)?;
        fence_logouts(self).await?;
        self.fence_moved::<SignInTables>(&GUARDED, &["INSERT", "UPDATE", "DELETE"])
            .await?;
        self.move_domain::<SignInTables>(home, ledger, floor, WRITES)
            .await
    }

    /// # Errors
    /// A failure leaves them where the next start finds them.
    pub async fn return_sign_ins(&self, ledger: &crate::actor_ledger::Ledger) -> Result<()> {
        let returning = self.go_back::<SignInTables>().await?;
        self.return_together(vec![returning], ledger, Box::new(|_| Ok(())))
            .await
    }
}
