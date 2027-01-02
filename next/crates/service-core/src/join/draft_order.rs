//! Ordering is separate from draft bodies, their edit revisions and timers.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::Transaction;
use std::collections::BTreeSet;

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_draft_order(
      session TEXT PRIMARY KEY, revision INTEGER NOT NULL) STRICT;
      CREATE TABLE IF NOT EXISTS service_draft_positions(
      session TEXT NOT NULL, id TEXT NOT NULL, rank INTEGER NOT NULL,
      PRIMARY KEY(session,id)) STRICT;",
    )?;
    Ok(())
}

impl Joined {
    pub(super) fn reorder_drafts(
        &self,
        who: Caller,
        q: DraftOrder,
        by: Option<&control::Order>,
    ) -> Result<DraftOrder> {
        let s = &q.session;
        ensure!(
            !self.db.needs_review() && self.owns_session(who, s),
            "unavailable"
        );
        self.db.write_with(|tx| {
            // Both membership and order are compared inside the same write.
            shelved::open(tx, s)?;
            ensure!(
                !manage::resting(tx, s)? && drafts::changes(tx, s)? == q.expected,
                "changed"
            );
            let mut read =
                tx.prepare("SELECT id FROM service_drafts WHERE session=? AND body IS NOT NULL")?;
            let mut ids = read
                .query_map([s], |r| r.get::<_, String>(0))?
                .collect::<rusqlite::Result<BTreeSet<_>>>()?;
            ensure!(
                ids.len() >= 2
                    && ids.len() == q.order.len()
                    && q.order.iter().all(|id| ids.remove(id)),
                "invalid permutation"
            );
            let order = with_reserved(tx, s, q.order.clone())?;
            tx.execute("DELETE FROM service_draft_positions WHERE session=?", [s])?;
            let mut write = tx.prepare("INSERT INTO service_draft_positions VALUES(?,?,?)")?;
            for (rank, id) in order.iter().enumerate() {
                write.execute((s, id, rank))?;
            }
            tx.execute(
                "INSERT INTO service_draft_order VALUES(?,1)
                ON CONFLICT(session) DO UPDATE SET revision=revision+1",
                [s],
            )?;
            control::Order::also(by, tx, self, s)
        })?;
        self.changed(s);
        Ok(q)
    }
    pub(crate) fn draft_order_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/drafts/order",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<DraftOrder>| async move {
                    if !matches!(who, Caller::Person { .. }) {
                        return Err(StatusCode::FORBIDDEN.into());
                    }
                    tokio::task::spawn_blocking(move || service.reorder_drafts(who, q, None))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map(Json)
                        .map_err(shelved::conflict)
                },
            ),
        )
    }
}

fn with_reserved(tx: &Transaction<'_>, s: &str, mut order: DraftIds) -> Result<DraftIds> {
    // Reorder the visible drafts around any slots awaiting a steer
    // receipt. A refusal can then restore the original rank.

    let mut positions = tx.prepare(
        "SELECT id,position FROM (
                    SELECT d.id, d.body IS NULL AS reserved,
                           row_number() OVER (ORDER BY p.rank IS NULL,p.rank,d.rowid)-1 AS position
                    FROM service_drafts d LEFT JOIN service_draft_positions p USING(session,id)
                    WHERE d.session=? AND (d.body IS NOT NULL OR EXISTS(
                       SELECT 1 FROM steer_reservations r WHERE r.session=d.session
                           AND r.id=d.id AND r.body IS NOT NULL)))
                 WHERE reserved ORDER BY position",
    )?;
    let mut rows = positions.query([s])?;
    while let Some(row) = rows.next()? {
        order.insert(row.get(1)?, row.get(0)?);
    }
    Ok(order)
}

#[test]
fn a_refusal_restores_the_exact_draft_in_its_slot_or_rolls_back_with_the_receipt() -> Result<()> {
    let mut db = rusqlite::Connection::open_in_memory()?;
    let tx = db.transaction()?;
    install(&tx)?;
    drafts::install(&tx)?;
    steer_source::install(&tx)?;
    tx.execute_batch(
        "CREATE TABLE service_steers(session TEXT,operation TEXT,effect TEXT,state TEXT);
        INSERT INTO service_steers VALUES('s','op','effect','sending');
        INSERT INTO service_drafts VALUES('s','middle',9,NULL),('s','a',1,x'01'),('s','b',1,x'02');
        INSERT INTO service_draft_positions VALUES('s','a',0),('s','middle',1),('s','b',2);",
    )?;
    let body = serde_json::to_vec(
        &json!({"text":"stored","content":[{"type":"image","digest":"a".repeat(64),"name":"pic"}]}),
    )?;
    tx.execute(
        "INSERT INTO steer_reservations VALUES('s','op','middle',?)",
        [&body],
    )?;
    assert_eq!(
        with_reserved(&tx, "s", vec!["b".into(), "a".into()])?,
        ["b", "middle", "a"]
    );
    tx.commit()?;
    let tx = db.transaction()?;
    steer::refused(&tx, "effect")?;
    tx.rollback()?;
    let tx = db.transaction()?;
    assert!(tx.prepare("SELECT 1 FROM service_drafts,service_steers WHERE id='middle' AND body IS NULL AND state='sending'")?.exists([])?);
    steer::refused(&tx, "effect")?;
    steer::refused(&tx, "effect")?;
    let restored=tx.query_row("SELECT body FROM service_drafts,service_steers WHERE id='middle' AND revision=10 AND state='not_delivered'",[],|r|r.get::<_,Vec<u8>>(0))?;
    assert_eq!(restored, body);
    Ok(())
}
