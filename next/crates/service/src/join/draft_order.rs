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
    fn reorder_drafts(&self, who: Caller, q: DraftOrder) -> Result<DraftOrder> {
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
            tx.execute("DELETE FROM service_draft_positions WHERE session=?", [s])?;
            let mut write = tx.prepare("INSERT INTO service_draft_positions VALUES(?,?,?)")?;
            for (rank, id) in q.order.iter().enumerate() {
                write.execute((s, id, rank))?;
            }
            tx.execute(
                "INSERT INTO service_draft_order VALUES(?,1)
                ON CONFLICT(session) DO UPDATE SET revision=revision+1",
                [s],
            )?;
            Ok(())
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
                    tokio::task::spawn_blocking(move || service.reorder_drafts(who, q))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map(Json)
                        .map_err(shelved::conflict)
                },
            ),
        )
    }
}
