//! Deletion proofs and fork operation receipts have no session foreign key.
//! Losing one on purge could authorize cleanup or make an operation fresh.
use anyhow::{Result, bail};
use rusqlite::Connection;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::{
    actor_ledger::{CoreTables, CoreTx, Ledger},
    store::{
        StorageBackend, Store,
        ledger_place::{Back, Domain, Place, Settle, Table},
        observed_sql as sql,
    },
};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub(in crate::store) struct Proof {
    session_id: String,
    runtime: String,
    execution: String,
    incarnation: String,
}

impl Proof {
    fn key(&self) -> &str {
        &self.session_id
    }

    fn fact(&self) -> Value {
        // Preserve the original placement in the before-choice copy even
        // when the chosen rows must keep the worktree.
        json!({"session_id": self.session_id, "kept": self.execution.is_empty(),
            "runtime":self.runtime,"execution":self.execution,"incarnation":self.incarnation})
    }

    // The empty placement is the purge writer's instruction to keep the worktree.
    fn uncertain(&mut self) {
        self.runtime.clear();
        self.execution.clear();
        self.incarnation.clear();
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize, sqlx::FromRow)]
pub(in crate::store) struct Receipt {
    owner_user_id: String,
    source_session_id: String,
    operation_id: String,
    fingerprint: String,
    destination_session_id: String,
    before_seq: i64,
    workspace_base: Option<String>,
    workspace_include_uncommitted: Option<i64>,
    state: String,
    created_at_ms: i64,
    updated_at_ms: i64,
}

impl Receipt {
    fn key(&self) -> (&str, &str, &str) {
        (
            &self.owner_user_id,
            &self.source_session_id,
            &self.operation_id,
        )
    }

    fn fact(&self) -> Value {
        json!({"source_session_id": self.source_session_id,
            "destination_session_id": self.destination_session_id,
            "state": self.state, "created_at_ms": self.created_at_ms, "updated_at_ms": self.updated_at_ms})
    }

    // Both states close a fork, but HISTORICAL takes "deleted" as proof
    // that the worktree may go. A restore cannot supply that proof.
    fn uncertain(&mut self) {
        "cleared".clone_into(&mut self.state);
    }
}

// Both domains keep independent marks and guards. The ledger holds the original
// row without reinterpreting nullable fields or normalizing historical values.
macro_rules! evidence {
    ($domain:ident, $row:ident, $place:ident, $name:literal, $main:literal,
     $keys:expr, $order:literal, $index:literal, $after:literal) => {
        pub(in crate::store) struct $domain;
        impl CoreTables for $domain {
            const NAME: &'static str = $name;
            const STEPS: &'static [&'static str] = &[concat!(
                "CREATE TABLE core_", $name, "_rows(
                    ordinal INTEGER PRIMARY KEY, body TEXT NOT NULL CHECK(json_valid(body))
                ) STRICT;
                CREATE UNIQUE INDEX core_", $name, "_identity ON core_", $name, "_rows(", $index, ");
                CREATE TABLE core_", $name, "_moved(
                    singleton INTEGER PRIMARY KEY CHECK(singleton=1),
                    at_ms INTEGER NOT NULL, generation TEXT NOT NULL DEFAULT '', restored INTEGER
                ) STRICT;"
            )];
        }

        impl $domain {
            pub(in crate::store) async fn current(store: &Store) -> Result<Vec<$row>> {
                let held = store.stay::<Self>().await?;
                match held.home() {
                    Some(home) => home.read::<Self, _>(Self::read).await,
                    None => Self::read_main(store).await,
                }
            }
        }

        impl Domain for $domain {
            const FORMAT: u32 = super::FORMAT;
            const REPEATS: bool = true;
            const COPY_IN_DOUBT: bool = true;
            const COMMAND: &'static str = "matrix operator home-domains";
            const GUARDED: &'static [&'static str] = &[$main];
            type Rows = Vec<$row>;

            fn place(store: &Store) -> &Place<Self> { &store.moved.$place }

            async fn read_main(store: &Store) -> Result<Self::Rows> {
                let StorageBackend::Sqlite(db) = &store.backend else {
                    bail!("only a SQLite Store has a ledger")
                };
                let rows = concat!("SELECT * FROM ",$main," ORDER BY ", $order);
                Ok(sql::query_as(rows).fetch_all(&db.pool).await?)
            }

            fn read(db: &Connection) -> Result<Self::Rows> {
                let mut query = db.prepare(concat!("SELECT body FROM core_", $name, "_rows ORDER BY ", $index))?;
                let rows = query.query_map([], |row| row.get::<_,String>(0))?;
                rows.map(|body| Ok(serde_json::from_str(&body?)?)).collect()
            }

            fn write(tx: &CoreTx<'_,Self>, rows: &Self::Rows, at: i64) -> Result<()> {
                for row in rows {
                    tx.execute(concat!("INSERT INTO core_", $name, "_rows(body) VALUES(?)"), [serde_json::to_string(row)?])?;
                }
                tx.execute(concat!("INSERT INTO core_", $name, "_moved(singleton,at_ms) VALUES(1,?)"), [at])?;
                Ok(())
            }
        }

        impl Back for $domain {
            const TABLES: &'static [&'static str] = &[concat!("core_", $name, "_rows"), concat!("core_", $name, "_moved")];
            fn for_main(db: &Connection) -> Result<Self::Rows> { Self::read(db) }
            fn tables(rows: &Self::Rows) -> Result<Vec<Table>> {
                Ok(vec![Table { name: $main, key: $keys, kept: &[],
                    rows: rows.iter().map(serde_json::to_value).collect::<Result<_,_>>()? }])
            }
        }

        impl Settle for $domain {
            type With = ();
            const AFTER: &'static str = $after;

            fn join(mut kept: Self::Rows, other: Option<&Self::Rows>, _with: &()) -> Result<Self::Rows> {
                let other = other.map_or(&[][..],Vec::as_slice);
                for row in &mut kept {
                    if !other.contains(row) || $row::open(row) { row.uncertain(); }
                }
                for row in other {
                    if !kept.iter().any(|own| own.key()==row.key()) {
                        let mut held = row.clone();
                        held.uncertain();
                        kept.push(held);
                    }
                }
                kept.sort_by(|a,b| a.key().cmp(&b.key()));
                Ok(kept)
            }

            fn facts(rows: &Self::Rows) -> Value {
                Value::Array(rows.iter().map($row::fact).collect())
            }

            fn copy(rows: &Self::Rows) -> Result<Value> { Ok(Self::facts(rows)) }

            fn loses(joined: &Self::Rows, sides: &[&Self::Rows]) -> Value {
                let gone = sides.iter().flat_map(|side| side.iter()).filter(|row| !joined.contains(row));
                Value::Array(gone.map($row::fact).collect())
            }

            async fn change_main(db: &mut sqlx::SqliteConnection, rows: &Self::Rows) -> Result<()> {
                sql::query(concat!("DELETE FROM ",$main)).execute(&mut *db).await?;
                for table in Self::tables(rows)? {
                    table.put_rows(db).await?;
                }
                Ok(())
            }

            fn clear(tx: &CoreTx<'_,Self>) -> Result<()> {
                for name in Self::TABLES {
                    tx.execute(&format!("DELETE FROM {name}"), [])?;
                }
                Ok(())
            }
        }
    };
}

impl Proof {
    const fn open(_: &Self) -> bool {
        false
    }
}

impl Receipt {
    fn open(&self) -> bool {
        !matches!(self.state.as_str(), "ready" | "deleted" | "cleared")
    }
}

evidence!(
    Proofs,
    Proof,
    worktree_proofs,
    "worktree_proofs",
    "worktree_deletions",
    &["session_id"],
    "session_id",
    "json_extract(body,'$.session_id')",
    "A worktree without matching proof on both sides stays."
);
evidence!(
    Receipts,
    Receipt,
    fork_receipts,
    "fork_receipts",
    "session_duplicate_receipts",
    &["owner_user_id", "source_session_id", "operation_id"],
    "owner_user_id,source_session_id,operation_id",
    "json_extract(body,'$.owner_user_id'),json_extract(body,'$.source_session_id'),json_extract(body,'$.operation_id')",
    "Disputed and unfinished fork operations stay closed. A new fork needs a new operation."
);

/// Use the ordinary guarded return transaction for just this domain.
pub(super) async fn return_one<D: Back>(store: &Store, ledger: &Ledger) -> Result<()> {
    let one = store.go_back::<D>().await?;
    store
        .return_together(vec![one], ledger, D::condition(store).await?)
        .await
}
