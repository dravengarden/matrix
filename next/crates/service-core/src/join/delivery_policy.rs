//! A picker preference only. Saving never edits the queue or wakes a worker.
use super::*;
use axum::{Extension, Json, Router, http::StatusCode, routing::post};
use rusqlite::{OptionalExtension, Transaction};

pub(super) fn install(tx: &Transaction<'_>) -> Result<()> {
    tx.execute_batch(
        "CREATE TABLE IF NOT EXISTS service_delivery_policy(
        session TEXT PRIMARY KEY,policy BLOB NOT NULL) STRICT;",
    )?;
    Ok(())
}

pub(super) fn read(tx: &Transaction<'_>, s: &str) -> Result<DeliveryPolicy> {
    let stored: Option<Vec<u8>> = tx
        .query_row(
            "SELECT policy FROM service_delivery_policy WHERE session=?",
            [s],
            |r| r.get(0),
        )
        .optional()?;
    Ok(match stored {
        Some(bytes) => serde_json::from_slice(&bytes)?,
        None => DeliveryPolicy {
            mode: DeliveryMode::Steer,
            revision: 0,
        },
    })
}

impl Joined {
    pub(super) fn preference(
        &self,
        who: Caller,
        q: PolicyRequest,
        order: Option<&control::Order>,
    ) -> Result<(StatusCode, Json<DeliveryPolicy>)> {
        let s = &q.session;
        ensure!(
            !self.db.needs_review() && self.owns_session(who, s),
            "unavailable"
        );
        let current = |tx: &Transaction<'_>| {
            shelved::open(tx, s)?;
            ensure!(!manage::resting(tx, s)?, "unavailable");
            read(tx, s)
        };
        let Some(mut policy) = q.policy else {
            return Ok((StatusCode::OK, Json(self.db.read_with(current)?)));
        };
        let (status,value)=self.db.write_with(|tx|{
            let saved=current(tx)?;
            if saved.revision!=policy.revision || saved.revision>=9007199254740991 {
                return Ok((StatusCode::CONFLICT,saved));
            }
            policy.revision+=1;
            tx.execute("INSERT INTO service_delivery_policy VALUES(?,?) ON CONFLICT(session) DO UPDATE SET policy=excluded.policy",
                (s,serde_json::to_vec(&policy)?))?;
            control::Order::also(order, tx, self, s)?;
            Ok((StatusCode::OK,policy))
        })?;
        if status == StatusCode::OK {
            self.changed(s);
        }
        Ok((status, Json(value)))
    }

    pub(crate) fn delivery_policy_routes(&self, enabled: bool) -> Router {
        if !enabled {
            return Router::new();
        }
        let service = self.clone();
        Router::new().route(
            "/v1/delivery-policy",
            post(
                move |Extension(who): Extension<Caller>, Json(q): Json<PolicyRequest>| async move {
                    if !matches!(who, Caller::Person { .. }) {
                        return Err(StatusCode::FORBIDDEN.into());
                    }
                    tokio::task::spawn_blocking(move || service.preference(who, q, None))
                        .await
                        .map_err(|_| StatusCode::INTERNAL_SERVER_ERROR)?
                        .map_err(|e| shelved::said(StatusCode::SERVICE_UNAVAILABLE, &e))
                },
            ),
        )
    }
}
