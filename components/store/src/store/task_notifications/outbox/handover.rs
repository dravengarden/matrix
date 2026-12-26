//! Like a call occurrence, the cause commits the full unpaid row. Only
//! committed rows reach Home. Home takes each key once, before Main forgets
//! it. The place guard spans both commits. Neither step sends a notification.
use super::{Outbox, delivery_present, sql};
use crate::store::ledger_place::Home;
use anyhow::Result;
use sqlx::SqlitePool;

pub(super) const ACCEPT: &str = "INSERT INTO core_outbox_intents
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8,'pending',NULL,?9
            WHERE NOT EXISTS(SELECT 1 FROM core_notifications_intents WHERE dedupe_key=?1)
            ON CONFLICT(dedupe_key) DO NOTHING";

pub(super) async fn prepare(pool: &SqlitePool) -> Result<()> {
    sql::query(
        "CREATE TABLE IF NOT EXISTS outbox_owed(
        dedupe_key TEXT PRIMARY KEY, owner_user_id TEXT NOT NULL,
        session_id TEXT NOT NULL REFERENCES sessions(id) ON DELETE CASCADE,
        category TEXT NOT NULL, destination TEXT NOT NULL, marker TEXT NOT NULL,
        due_at_ms INTEGER NOT NULL, expires_at_ms INTEGER NOT NULL,
        created_at_ms INTEGER NOT NULL) STRICT",
    )
    .execute(pool)
    .await?;
    Ok(())
}

pub(in crate::store) const OWED: &str = "INSERT INTO outbox_owed
    SELECT $1,s.owner_user_id,s.id,$2,$3,$4,$5,$6,$7 FROM sessions s
    WHERE s.id=$8 AND s.owner_user_id IS NOT NULL AND s.system=FALSE
    ON CONFLICT(dedupe_key) DO NOTHING";

pub(super) async fn installed(pool: &SqlitePool) -> Result<bool> {
    Ok(sql::query_scalar(
        "SELECT EXISTS(SELECT 1 FROM sqlite_schema WHERE type='table' AND name='outbox_owed')",
    )
    .fetch_one(pool)
    .await?)
}

// Serialize with purge and other takers. Home's transaction uses only its
// own connection. An interrupted acknowledgement leaves the original rows.
pub(in crate::store) async fn complete(pool: &SqlitePool, home: &Home) -> Result<()> {
    type Row = (
        String,
        String,
        String,
        String,
        String,
        String,
        i64,
        i64,
        i64,
    );
    while sql::query_scalar::<_, bool>("SELECT EXISTS(SELECT 1 FROM outbox_owed)")
        .fetch_one(pool)
        .await?
    {
        let mut tx = sql::immediate(pool, "outbox::complete").await?;
        let rows: Vec<Row> = sql::query_as("DELETE FROM outbox_owed WHERE rowid IN (SELECT rowid FROM outbox_owed ORDER BY rowid LIMIT 128)
            RETURNING dedupe_key,owner_user_id,session_id,category,destination,marker,due_at_ms,expires_at_ms,created_at_ms")
            .fetch_all(&mut *tx)
            .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("outbox cause committed")?;
        home.write::<Outbox, _>(move |db| {
            delivery_present(db)?;
            for row in rows {
                db.execute(ACCEPT, row)?;
            }
            Ok(())
        })
        .await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("outbox home committed")?;

        sql::commit(tx).await?;
        #[cfg(test)]
        crate::store::preferences::faults::hit("outbox acknowledged")?;
    }
    Ok(())
}
