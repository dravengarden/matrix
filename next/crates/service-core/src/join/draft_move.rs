//! Moving a parked draft never asks the worker to run anything.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch("CREATE TABLE IF NOT EXISTS draft_moves(
        session TEXT NOT NULL,operation TEXT NOT NULL,request BLOB NOT NULL,
        PRIMARY KEY(session,operation)) STRICT; CREATE TABLE IF NOT EXISTS draft_departures(session TEXT NOT NULL,id TEXT NOT NULL,revision INTEGER NOT NULL,PRIMARY KEY(session,id)) STRICT;")?;
    Ok(())
}

impl Joined {
    pub(super) fn move_draft(
        &self,
        who: Caller,
        q: MoveDraft,
        order: Option<&control::Order>,
    ) -> Result<MoveDraft> {
        let from = &q.session;
        let to = &q.to_session;
        ensure!(
            from != to
                && !self.db.needs_review()
                && self.owns_session(who.clone(), from)
                && self.owns_session(who, to),
            "unavailable"
        );
        let target = self.registration(to)?;
        let encoded = serde_json::to_vec(&q)?;
        self.db.write_with(|tx| {
            let prior = tx.query_row("SELECT request FROM draft_moves WHERE session=? AND operation=?",
                (from,&q.operation), |r| r.get::<_,Vec<u8>>(0)).optional()?;
            if let Some(bytes) = prior {
                ensure!(bytes == encoded, "operation conflict");
                return Ok(());
            }
            shelved::open(tx,from)?;
            shelved::open(tx,to)?;
            ensure!(!manage::resting(tx,from)? && !manage::resting(tx,to)?, "unavailable");
            let id = &q.draft.id;
            let bytes: Vec<u8> = tx.query_row(
                "SELECT body FROM service_drafts WHERE session=? AND id=? AND revision=?",
                (from,id,q.draft.revision), |r| r.get(0))?;
            let body: uploads::More = serde_json::from_slice(&bytes)?;

            // A return to a former session must advance its revision too.
            // Never overwrite another live draft, or revive a sent one.
            let previous: Option<u64> = tx.query_row(
                "SELECT revision FROM service_drafts WHERE session=? AND id=? AND body IS NULL",
                (to,id), |r| r.get(0)).optional()?;
            if let Some(revision) = previous {
                ensure!(tx.query_row("SELECT EXISTS(SELECT 1 FROM draft_departures WHERE session=? AND id=? AND revision=?)",
                    (to,id,revision), |r| r.get::<_,bool>(0))?, "identity conflict");
                tx.execute("DELETE FROM service_drafts WHERE session=? AND id=?", (to,id))?;
            } else {
                ensure!(!tx.query_row("SELECT EXISTS(SELECT 1 FROM service_ops WHERE session=? AND id=?)",
                    (to,command(id)), |r| r.get::<_,bool>(0))?, "identity conflict");
            }
            if timers::timed(tx,from,&q.draft)? {
                ensure!(self.offers.schedule_draft,"scheduling unavailable");
                timers::permitted(self,&target)?;
                self.check_text(&target,&body.text)?;
                tx.execute("UPDATE draft_timers SET session=?,revision=?,account=? WHERE session=? AND id=?",
                    (to,previous.unwrap_or(0)+1,target.account().unwrap_or(&self.original),from,id))?;
            }
            drafts::take(tx,from,&q.draft)?;
            drafts::keep(tx,to,id,&body)?;
            tx.execute("UPDATE service_drafts SET revision=? WHERE session=? AND id=?",
                (previous.unwrap_or(0)+1,to,id))?;
            tx.execute("INSERT OR REPLACE INTO draft_departures VALUES(?,?,?)",
                (from,id,q.draft.revision+1))?;
            tx.execute("INSERT INTO draft_moves VALUES(?,?,?)", (from,&q.operation,encoded))?;
            control::Order::also(order, tx, self, to)
        })?;
        self.changed(from);
        self.changed(to);
        Ok(q)
    }

    pub(crate) fn transfer_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/drafts/move",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<MoveDraft>| async move {
                    tokio::task::spawn_blocking(move || service.move_draft(who, q, None))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map(Json)
                        .map_err(shelved::conflict)
                },
            ),
        )
    }
}
