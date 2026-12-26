//! What [`crate::session_details`] lists, read from the main Store.

use anyhow::{Context as _, Result};
use sqlx::{Column as _, Row as _, SqliteConnection};

use super::{Store, cell, read, sql};
use crate::session_details::{Details, Row, TABLES, Table};

impl Store {
    /// The details of a session, all of one moment. `None` when there is no such
    /// session.
    ///
    /// # Errors
    /// Outside SQLite, or when a row cannot be read.
    pub async fn session_details(&self, session: &str) -> Result<Option<Details>> {
        let db = self.session_source()?;
        let moved = self.work_in_ledger(session).await?;
        let mut tx = sql::begin(&db.pool).await?;
        let Some(stored) = read(&mut tx, session, &moved).await? else {
            return Ok(None);
        };
        let mut all = Vec::new();
        for table in TABLES {
            all.push(rows(&mut tx, *table, session).await?);
        }
        sql::rollback(tx).await?;
        let details = Details::of(&stored.columns, &stored.settings, all)
            .context("a column of the session is missing")?;
        Ok(Some(details))
    }
}

async fn rows(db: &mut SqliteConnection, table: Table, session: &str) -> Result<Vec<Row>> {
    let columns = [table.key, table.columns].concat().join(",");
    let order = match table.key {
        [] => "session_id".to_owned(),
        key => key.join(","),
    };
    let query = format!(
        "SELECT {columns} FROM {} WHERE session_id=$1 ORDER BY {order}",
        table.name
    );
    let found = sql::query(&query)
        .bind(session)
        .fetch_all(db)
        .await
        .with_context(|| format!("read {}", table.name))?;
    let row = |row: &sqlx::sqlite::SqliteRow| {
        let cells = row.columns().iter();
        cells
            .map(|column| Ok((column.name().to_owned(), cell(row, column.ordinal())?)))
            .collect::<Result<Row>>()
    };
    found.iter().map(row).collect()
}
