use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

pub(super) async fn begin_write_tx_sqlite(
    pool: &sqlx::SqlitePool,
) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>> {
    sql::immediate(pool, "transactions::begin_write_tx_sqlite")
        .await
        .context("begin SQLite immediate write tx")
}

pub(super) async fn begin_read_tx_sqlite(
    pool: &sqlx::SqlitePool,
) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>> {
    sql::begin_with(pool, "BEGIN DEFERRED")
        .await
        .context("begin SQLite snapshot read tx")
}
