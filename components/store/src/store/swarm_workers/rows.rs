use super::{
    Back, Connection, CoreTables, CoreTx, Domain, Place, Result, StorageBackend, Store, Table,
    Workers, WorkersView, ensure, ledger_format, recovery, sql,
};
use serde::{Serialize, de::DeserializeOwned};
use serde_json::Value;

pub(super) const MAIN: [&str; 5] = [
    "subagent_sessions",
    "subagent_turns",
    "subagent_notices",
    "swarm_worker_cleanup",
    "swarm_worker_history",
];

/// Only a host opening this dark domain needs the fallback for parents that
/// do not exist in the restored file. Create it before installing guards.
pub(super) async fn prepare(store: &Store) -> Result<()> {
    let StorageBackend::Sqlite(db) = &store.backend else {
        anyhow::bail!("workers require SQLite")
    };
    sql::query(
        "CREATE TABLE IF NOT EXISTS swarm_worker_cleanup(
        identity TEXT PRIMARY KEY, entry TEXT NOT NULL) STRICT",
    )
    .execute(&db.pool)
    .await?;
    sql::query(
        "CREATE TABLE IF NOT EXISTS swarm_worker_history(
        identity TEXT PRIMARY KEY, entry TEXT NOT NULL) STRICT",
    )
    .execute(&db.pool)
    .await?;
    // History can also belong to a parent missing from an older copy. Only
    // an actual deletion, never absence alone, purges that parent's text.
    sql::query(
        "CREATE TRIGGER IF NOT EXISTS swarm_worker_history_purge
        AFTER DELETE ON sessions BEGIN DELETE FROM swarm_worker_history
        WHERE json_extract(entry,'$.parent_session_id')=OLD.id; END",
    )
    .execute(&db.pool)
    .await?;
    Ok(())
}

impl CoreTables for Workers {
    const NAME: &'static str = "swarm_workers";
    const STEPS: &'static [&'static str] = &["
        CREATE TABLE core_swarm_workers_sessions(
            id TEXT PRIMARY KEY CHECK(id IS json_extract(entry,'$.subagent_id')),
            entry TEXT NOT NULL
        ) STRICT;
        CREATE TABLE core_swarm_workers_turns(
            id TEXT NOT NULL REFERENCES core_swarm_workers_sessions(id) CHECK(id IS json_extract(entry,'$.subagent_id')),
            seq INTEGER NOT NULL CHECK(seq IS json_extract(entry,'$.turn_seq')),
            entry TEXT NOT NULL,
            PRIMARY KEY(id,seq)
        ) STRICT;
        CREATE TABLE core_swarm_workers_notices(
            completion TEXT PRIMARY KEY CHECK(completion IS json_extract(entry,'$.completion_id')),
            id TEXT NOT NULL CHECK(id IS json_extract(entry,'$.subagent_id')),
            seq INTEGER NOT NULL CHECK(seq IS json_extract(entry,'$.turn_seq')),
            entry TEXT NOT NULL,
            FOREIGN KEY(id,seq) REFERENCES core_swarm_workers_turns(id,seq)
        ) STRICT;
        CREATE TABLE core_swarm_workers_moved(
            singleton INTEGER PRIMARY KEY CHECK(singleton=1),
            at_ms INTEGER NOT NULL,
            generation TEXT NOT NULL DEFAULT '',
            restored INTEGER
        ) STRICT;
    ", "
        CREATE UNIQUE INDEX core_swarm_workers_start_operation
            ON core_swarm_workers_sessions(json_extract(entry,'$.parent_session_id'),
                                           json_extract(entry,'$.operation_id'));
        CREATE UNIQUE INDEX core_swarm_workers_child
            ON core_swarm_workers_sessions(json_extract(entry,'$.child_session_id'));
        CREATE UNIQUE INDEX core_swarm_workers_turn_operation
            ON core_swarm_workers_turns(id,json_extract(entry,'$.operation_id'));
    ", "
        CREATE TABLE core_swarm_workers_cleanup(
            identity TEXT PRIMARY KEY, entry TEXT NOT NULL
        ) STRICT;
    ", "
        CREATE TABLE core_swarm_workers_history(
            identity TEXT PRIMARY KEY, entry TEXT NOT NULL
        ) STRICT;
    "];
}

// A new column, a missing field or a lossy conversion must stop the copy.
pub(super) fn decode<T: DeserializeOwned + Serialize>(text: &str) -> Result<T> {
    let mut value: Value = serde_json::from_str(text)?;
    for name in ["enable_write_tools", "enable_mcp_tools"] {
        if let Some(field) = value.get_mut(name)
            && let Some(bit @ (0 | 1)) = field.as_i64()
        {
            *field = Value::Bool(bit == 1);
        }
    }
    let row = serde_json::from_value(value.clone())?;
    ensure!(
        serde_json::to_value(&row)? == value,
        "worker row changed during decoding"
    );
    Ok(row)
}

async fn main_rows<T: DeserializeOwned + Serialize>(
    db: &mut sqlx::SqliteConnection,
    table: &str,
    order: &str,
) -> Result<Vec<T>> {
    let columns: Vec<String> = sql::query_scalar("SELECT name FROM pragma_table_info(?)")
        .bind(table)
        .fetch_all(&mut *db)
        .await?;
    let mut pairs = Vec::new();
    for name in columns {
        ensure!(
            name.bytes().all(|b| b.is_ascii_lowercase() || b == b'_'),
            "unexpected worker column"
        );
        pairs.push(format!("'{name}',{name}"));
    }
    let select = format!(
        "SELECT json_object({}) FROM {table} ORDER BY {order}",
        pairs.join(",")
    );
    let rows: Vec<String> = sql::query_scalar(&select).fetch_all(db).await?;
    rows.iter().map(|row| decode(row)).collect()
}

fn entries<T: DeserializeOwned + Serialize>(db: &Connection, select: &str) -> Result<Vec<T>> {
    db.prepare(select)?
        .query_map([], |r| r.get::<_, String>(0))?
        .map(|row| decode(&row?))
        .collect()
}

impl Domain for Workers {
    const FORMAT: u32 = ledger_format::SWARM_WORKERS;
    const REPEATS: bool = true;
    const GUARDED: &'static [&'static str] = &MAIN;
    const WITH_SESSION: bool = true;
    const COPY_IN_DOUBT: bool = true;
    const COMMAND: &'static str = "matrix operator home-domains";
    type Rows = WorkersView;
    fn place(store: &Store) -> &Place<Self> {
        &store.moved.swarm_workers
    }

    async fn read_main(store: &Store) -> Result<WorkersView> {
        let StorageBackend::Sqlite(db) = &store.backend else {
            anyhow::bail!("workers require SQLite")
        };
        let mut tx = sql::begin(&db.pool).await?;
        let rows = WorkersView {
            history: sql::query_scalar::<_, String>("SELECT entry FROM swarm_worker_history")
                .fetch_all(&mut *tx)
                .await?
                .iter()
                .map(|s| decode(s))
                .collect::<Result<_>>()?,
            detached: sql::query_scalar::<_, String>(
                "SELECT entry FROM swarm_worker_cleanup ORDER BY identity",
            )
            .fetch_all(&mut *tx)
            .await?
            .iter()
            .map(|s| decode(s))
            .collect::<Result<_>>()?,
            sessions: main_rows(&mut tx, MAIN[0], "subagent_id").await?,
            turns: main_rows(&mut tx, MAIN[1], "subagent_id,turn_seq").await?,
            notices: main_rows(&mut tx, MAIN[2], "completion_id").await?,
        };
        sql::commit(tx).await?;
        rows.checked()
    }

    fn read(db: &Connection) -> Result<WorkersView> {
        WorkersView {
            history: entries(db, "SELECT entry FROM core_swarm_workers_history")?
                .into_iter()
                .collect(),
            detached: entries(
                db,
                "SELECT entry FROM core_swarm_workers_cleanup ORDER BY identity",
            )?,
            sessions: entries(
                db,
                "SELECT entry FROM core_swarm_workers_sessions ORDER BY id",
            )?,
            turns: entries(
                db,
                "SELECT entry FROM core_swarm_workers_turns ORDER BY id,seq",
            )?,
            notices: entries(
                db,
                "SELECT entry FROM core_swarm_workers_notices ORDER BY completion",
            )?,
        }
        .checked()
    }

    fn write(tx: &CoreTx<'_, Self>, rows: &WorkersView, at_ms: i64) -> Result<()> {
        for item in &rows.history {
            tx.execute(
                "INSERT INTO core_swarm_workers_history VALUES(?,?)",
                item.stored()?,
            )?;
        }
        for s in &rows.detached {
            tx.execute(
                "INSERT INTO core_swarm_workers_cleanup VALUES(?,?)",
                rusqlite::params![recovery::identity(s), serde_json::to_string(s)?],
            )?;
        }
        for s in &rows.sessions {
            tx.execute(
                "INSERT INTO core_swarm_workers_sessions VALUES(?,?)",
                rusqlite::params![s.subagent_id, serde_json::to_string(s)?],
            )?;
        }
        for t in &rows.turns {
            tx.execute(
                "INSERT INTO core_swarm_workers_turns VALUES(?,?,?)",
                rusqlite::params![t.subagent_id, t.turn_seq, serde_json::to_string(t)?],
            )?;
        }
        for n in &rows.notices {
            tx.execute(
                "INSERT INTO core_swarm_workers_notices VALUES(?,?,?,?)",
                rusqlite::params![
                    n.completion_id,
                    n.subagent_id,
                    n.turn_seq,
                    serde_json::to_string(n)?
                ],
            )?;
        }
        tx.execute(
            "INSERT INTO core_swarm_workers_moved(singleton,at_ms) VALUES(1,?)",
            [at_ms],
        )?;
        Ok(())
    }
}

impl Back for Workers {
    const TABLES: &'static [&'static str] = &[
        "core_swarm_workers_notices",
        "core_swarm_workers_turns",
        "core_swarm_workers_sessions",
        "core_swarm_workers_cleanup",
        "core_swarm_workers_history",
        "core_swarm_workers_moved",
    ];
    fn for_main(db: &Connection) -> Result<WorkersView> {
        Self::read(db)
    }
    fn tables(rows: &WorkersView) -> Result<Vec<Table>> {
        fn table(
            name: &'static str,
            key: &'static [&'static str],
            items: &[impl Serialize],
        ) -> Result<Table> {
            Ok(Table {
                name,
                key,
                kept: &[],
                rows: items
                    .iter()
                    .map(serde_json::to_value)
                    .collect::<serde_json::Result<_>>()?,
            })
        }
        Ok(vec![
            table(MAIN[0], &["subagent_id"], &rows.sessions)?,
            table(MAIN[1], &["subagent_id", "turn_seq"], &rows.turns)?,
            table(MAIN[2], &["completion_id"], &rows.notices)?,
            Table {
                name: MAIN[3],
                key: &["identity"],
                kept: &[],
                rows: rows
                    .detached
                    .iter()
                    .map(|s| {
                        let entry = serde_json::to_string(s)?;
                        Ok(serde_json::json!({"identity": recovery::identity(s), "entry": entry}))
                    })
                    .collect::<Result<_>>()?,
            },
            Table {
                name: MAIN[4],
                key: &["identity"],
                kept: &[],
                rows: rows
                    .history
                    .iter()
                    .map(|item| {
                        let [identity, entry] = item.stored()?;
                        Ok(serde_json::json!({"identity": identity, "entry": entry}))
                    })
                    .collect::<Result<_>>()?,
            },
        ])
    }
}
