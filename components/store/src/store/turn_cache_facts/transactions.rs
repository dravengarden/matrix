use crate::store::observed_sql as sql;
use anyhow::{Context as _, Result};

pub(super) async fn begin_write_tx_pg(
    pool: &sqlx::PgPool,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    sql::begin(pool).await.context("begin PostgreSQL write tx")
}

pub(super) async fn begin_write_tx_sqlite(
    pool: &sqlx::SqlitePool,
) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>> {
    sql::immediate(pool, "transactions::begin_write_tx_sqlite")
        .await
        .context("begin SQLite immediate write tx")
}

pub(super) async fn begin_read_tx_pg(
    pool: &sqlx::PgPool,
) -> Result<sqlx::Transaction<'_, sqlx::Postgres>> {
    sql::begin_with(
        pool,
        "BEGIN TRANSACTION ISOLATION LEVEL REPEATABLE READ READ ONLY",
    )
    .await
    .context("begin PostgreSQL repeatable-read snapshot tx")
}

pub(super) async fn begin_read_tx_sqlite(
    pool: &sqlx::SqlitePool,
) -> Result<sqlx::Transaction<'_, sqlx::Sqlite>> {
    sql::begin_with(pool, "BEGIN DEFERRED")
        .await
        .context("begin SQLite snapshot read tx")
}
