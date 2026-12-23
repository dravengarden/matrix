//! The statements for the main Store, on the rows of the ledger. Each table has
//! its old name and columns there, so both places run the same text.
use std::sync::{Arc, LazyLock};

use anyhow::Result;
pub(super) use rusqlite::types::Value;
use rusqlite::{Connection, Row, params_from_iter};

use super::{Head, ProfileHead, ProfileRow, RouteRow};
use crate::store::{
    agents::home::rows::{CatalogTables, TABLES},
    ledger_place::Home,
    reader_floor::AgentDecision,
};

static TABLES_BY_NAME: LazyLock<String> = LazyLock::new(|| {
    let mut tables = Vec::new();
    for table in &TABLES {
        let columns: Vec<_> = table
            .columns
            .iter()
            .map(|(ledger, main)| format!("{ledger} AS {main}"))
            .collect();
        for kind in table.kinds() {
            let filter = if table.kinds {
                format!(" WHERE kind='{kind}'")
            } else {
                String::new()
            };
            tables.push(format!(
                "{} AS NOT MATERIALIZED (SELECT {} FROM {}{filter})",
                table.main(kind),
                columns.join(","),
                table.ledger
            ));
        }
    }
    format!("WITH {} ", tables.join(","))
});

pub(super) trait Stored: Sized + Send + 'static {
    fn read(row: &Row<'_>) -> rusqlite::Result<Self>;
}

macro_rules! columns {
    ($($type:ty),*) => {$(
        impl Stored for $type {
            fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
                row.get(0)
            }
        }
    )*};
}
columns!(String, i64, Option<i64>);

macro_rules! tuples {
    ($($type:ty),*) => {$(
        impl Stored for $type {
            fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
                row.try_into()
            }
        }
    )*};
}
tuples!(
    (i64, String),
    (String, String),
    (String, Option<String>),
    (String, String, bool),
    (String, i64, i64),
    (String, i64, Option<String>, String, String)
);

macro_rules! structs {
    ($($type:ident { $($column:ident),* })*) => {$(
        impl Stored for $type {
            fn read(row: &Row<'_>) -> rusqlite::Result<Self> {
                Ok(Self { $($column: row.get(stringify!($column))?),* })
            }
        }
    )*};
}
structs! {
    Head { name, archived, current_revision, slug, alias_of }
    RouteRow { role, class, schema_version, agent_ids, pinned_revisions, revision, overlay }
    ProfileRow { id, revision, payload, digest, agent_id, shared }
    ProfileHead { revision, payload, digest, archived }
    AgentDecision {
        id, name, archived, runtime, backend, account, preset, model, effort, tools, skills
    }
}

pub(super) async fn fetch_all<T: Stored>(
    home: &Arc<Home>,
    query: &str,
    values: Vec<Value>,
) -> Result<Vec<T>> {
    let query = format!("{}{}", *TABLES_BY_NAME, query.replace('$', "?"));
    let read = move |db: &Connection| {
        let mut query = db.prepare_cached(&query)?;
        let rows = query.query_map(params_from_iter(values), T::read)?;
        Ok(rows.collect::<rusqlite::Result<_>>()?)
    };
    home.read::<CatalogTables, _>(read).await
}

pub(super) async fn fetch_optional<T: Stored>(
    home: &Arc<Home>,
    query: &str,
    values: Vec<Value>,
) -> Result<Option<T>> {
    let rows = fetch_all(home, query, values).await?;
    Ok(rows.into_iter().next())
}

pub(super) async fn fetch_one<T: Stored>(
    home: &Arc<Home>,
    query: &str,
    values: Vec<Value>,
) -> Result<T> {
    // The answer of the main Store where a row must exist.
    let row = fetch_optional(home, query, values).await?;
    row.ok_or_else(|| sqlx::Error::RowNotFound.into())
}
