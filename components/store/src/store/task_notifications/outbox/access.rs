//! The existing service decides what to notify. These operations only retain
//! the occurrence and the evidence of who has already taken it.
use super::*;
use crate::{
    store::{ledger_place::Home, task_notifications::Intent},
    task_notifications::Occurrence,
};
use rusqlite::params;
use std::sync::Arc;

pub(in crate::store) async fn record(
    store: &Store,
    home: &Home,
    occurrence: &Occurrence,
    now: i64,
) -> Result<bool> {
    let session = occurrence.session_id.clone();
    let owner: Option<String> = sql::query_scalar(
        "SELECT owner_user_id FROM sessions WHERE id=$1 AND owner_user_id IS NOT NULL AND system=FALSE")
        .bind(&session).fetch_optional(&store.sqlite().pool).await?;
    let Some(owner) = owner else { return Ok(false) };
    let key = occurrence.dedupe_key.clone();
    let destination = occurrence.destination.clone();
    let marker = occurrence.marker.clone();
    let category = occurrence.category;
    home.write::<Outbox, _>(move |tx| {
        let inserted = tx.execute(
            "INSERT INTO core_outbox_intents
            SELECT ?1,?2,?3,?4,?5,?6,?7,?8,'pending',NULL,?9
            WHERE NOT EXISTS(SELECT 1 FROM core_notifications_intents WHERE dedupe_key=?1)
            ON CONFLICT(dedupe_key) DO NOTHING",
            params![
                key,
                owner,
                session,
                category.code(),
                destination,
                marker,
                now.saturating_add(category.delay_ms()),
                now.saturating_add(category.ttl_ms()),
                now
            ],
        )?;
        Ok(inserted == 1)
    })
    .await
}

// A failed freeze_audience can also leave a committed Take between two
// polls. Keep the normal poll read-only. When a taken row is in the batch,
// repair it and refill the batch in the same ledger transaction.
pub(in crate::store) async fn due(home: &Arc<Home>, now: i64, limit: i64) -> Result<Vec<Intent>> {
    let batch = home
        .read::<Outbox, _>(move |db| due_rows(db, now, limit))
        .await?;
    if let Some(batch) = batch {
        return Ok(batch);
    }
    home.write::<Outbox, _>(move |tx| {
        acknowledge_taken(tx)?;
        due_rows(tx, now, limit)?.context("unacknowledged notification audience")
    })
    .await
}

fn due_rows(db: &Connection, now: i64, limit: i64) -> Result<Option<Vec<Intent>>> {
    let mut query = db.prepare(
        "SELECT dedupe_key,owner_user_id,session_id,category,destination,marker,expires_at_ms,
         EXISTS(SELECT 1 FROM core_notifications_intents n WHERE n.dedupe_key=i.dedupe_key)
         FROM core_outbox_intents i WHERE state='pending' AND expanded_at_ms IS NULL AND due_at_ms<=?
         ORDER BY due_at_ms,dedupe_key LIMIT ?",
    )?;
    let mut rows = query.query([now, limit])?;
    let mut batch = Vec::new();
    while let Some(row) = rows.next()? {
        if row.get::<_, bool>(7)? {
            return Ok(None);
        }
        let fields = (
            row.get(0)?,
            row.get(1)?,
            row.get(2)?,
            row.get(3)?,
            row.get(4)?,
            row.get(5)?,
            row.get(6)?,
        );
        batch.push(super::super::intent(fields).context("unknown notification category")?);
    }
    Ok(Some(batch))
}

pub(in crate::store) async fn finish(home: &Home, key: &str, state: &str) -> Result<()> {
    ensure!(
        matches!(state, "expired" | "resolved"),
        "invalid terminal notification state"
    );
    let (key, state) = (key.to_owned(), state.to_owned());
    home.write::<Outbox, _>(move |tx| {
        tx.execute(
            "UPDATE core_outbox_intents SET state=? WHERE dedupe_key=? AND state='pending'
                    AND expanded_at_ms IS NULL",
            [state, key],
        )?;
        Ok(())
    })
    .await
}

pub(in crate::store) async fn taken(home: &Home, key: &str, now: i64) -> Result<()> {
    let key = key.to_owned();
    home.write::<Outbox, _>(move |tx| {
        let changed = tx.execute("UPDATE core_outbox_intents AS i SET expanded_at_ms=coalesce(expanded_at_ms,?1)
            WHERE dedupe_key=?2 AND EXISTS(SELECT 1 FROM core_notifications_intents n
            WHERE n.dedupe_key=i.dedupe_key AND n.owner=i.owner_user_id AND n.session=i.session_id)",
            params![now, key])?;
        ensure!(changed == 1, "notification audience not committed by the delivery actor");
        Ok(())
    }).await
}

pub(in crate::store) async fn oldest(home: &Arc<Home>) -> Result<Option<i64>> {
    home.read::<Outbox, _>(|db| Ok(db.query_row(
        "SELECT min(due_at_ms) FROM core_outbox_intents WHERE state='pending' AND expanded_at_ms IS NULL",
        [],|row|row.get(0))?)).await
}
