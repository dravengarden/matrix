//! Hiding a completed call never removes a conversation or changes its receipt.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::post};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS hidden_calls(
        call TEXT PRIMARY KEY REFERENCES agent_calls(call)) STRICT;
        CREATE TABLE IF NOT EXISTS call_visibility_receipts(
        session TEXT, operation TEXT, request TEXT NOT NULL, result TEXT NOT NULL,
        PRIMARY KEY(session,operation)) STRICT;",
    )?;
    Ok(())
}

impl Joined {
    fn call_visibility(&self, who: Caller, q: VisibilityRead) -> Result<VisibilityResult> {
        ensure!(self.owns_session(who, &q.session), "missing session");
        self.db.read_with(|tx| {
            let mut stmt=tx.prepare("SELECT 1 FROM hidden_calls JOIN agent_calls USING(call) WHERE caller=? AND call=? AND state IN ('finished','failed','stopped')")?;
            let mut call_ids = Vec::new();
            for id in q.call_ids {
                if stmt.exists((&q.session,&id))? {call_ids.push(id);}
            }
            Ok(VisibilityResult{call_ids})
        })
    }

    pub(super) fn dismiss_calls(
        &self,
        who: Caller,
        q: PersonDismiss,
        order: Option<&control::Order>,
    ) -> Result<VisibilityResult> {
        ensure!(
            self.owns_session(who, &q.session) && !self.db.needs_review(),
            "missing session"
        );
        let request = serde_json::to_string(&q)?;
        self.db.write_with(|tx| {
            let prior=tx.query_row("SELECT request,result FROM call_visibility_receipts WHERE session=? AND operation=?",(&q.session,&q.operation),|r| Ok((r.get::<_,String>(0)?,r.get::<_,String>(1)?))).optional()?;
            if let Some((input,result))=prior {
                ensure!(input==request,"operation conflict");
                return Ok(serde_json::from_str(&result)?);
            }
            shelved::open(tx,&q.session)?;
            let mut eligible=tx.prepare("SELECT 1 FROM agent_calls WHERE caller=? AND call=? AND state IN ('finished','failed','stopped')")?;
            let mut call_ids=Vec::new();
            for id in q.call_ids {
                if !eligible.exists((&q.session,&id))? || call_ids.contains(&id) {continue;}
                if q.dismissed {
                    tx.execute("INSERT OR IGNORE INTO hidden_calls VALUES(?)",[&id])?;
                } else {
                    tx.execute("DELETE FROM hidden_calls WHERE call=?",[&id])?;
                }
                call_ids.push(id);
            }
            ensure!(!call_ids.is_empty(),"no settled calls");
            let result=VisibilityResult{call_ids};
            tx.execute("INSERT INTO call_visibility_receipts VALUES(?,?,?,?)",(&q.session,&q.operation,request,serde_json::to_string(&result)?))?;
            control::Order::also(order, tx, self, &q.session)?;
            Ok(result)
        })
    }

    pub(crate) fn visibility_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let reader = self.clone();
        let writer = self.clone();
        Router::new()
            .route(
                "/v1/calls/hidden",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<VisibilityRead>| {
                        run(move || reader.call_visibility(w, q))
                    },
                ),
            )
            .route(
                "/v1/calls/dismiss",
                post(
                    move |Extension(w): Extension<Caller>, Json(q): Json<PersonDismiss>| {
                        run(move || writer.dismiss_calls(w, q, None))
                    },
                ),
            )
    }
}
async fn run(
    f: impl FnOnce() -> Result<VisibilityResult> + Send + 'static,
) -> Result<Json<VisibilityResult>, shelved::Refused> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|_| Code::INTERNAL_SERVER_ERROR)?
        .map(Json)
        .map_err(shelved::conflict)
}
