//! The person's Review surface. No command line, checkout, or Machine comes
//! from the page. Renew only the same session lifetime, even across a lost reply.
use super::machine::Machines;
use crate::{
    http::Caller,
    join::{Joined, manage::Place},
};
use axum::{Extension, Json, Router, extract::Path, http::StatusCode as Code, routing::get};
use machine_wire::{CheckAction, CheckoutView};
use serde::Deserialize;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{sync::Arc, time::Duration};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Start {
    operation: String,
    check: String,
    epoch: String,
}

#[derive(Clone)]
struct Client {
    service: Joined,
    peers: Arc<Machines>,
    boot: [u8; 16],
    session: String,
    who: Caller,
}
type Reply = Result<Json<Value>, Code>;

pub(super) fn routes(service: Joined, peers: Arc<Machines>) -> anyhow::Result<Router> {
    let mut boot = [0; 16];
    getrandom::fill(&mut boot).map_err(|_| anyhow::anyhow!("check epoch unavailable"))?;
    let client = move |session: String, who: Caller| Client {
        service: service.clone(),
        peers: peers.clone(),
        boot,
        session,
        who,
    };
    let list = client.clone();
    Ok(Router::new().route(
        "/v1/checks/{session}",
        get(
            move |Path(s): Path<String>, Extension(w): Extension<Caller>| async move {
                list(s, w).handle(None).await
            },
        )
        .post(
            move |Path(s): Path<String>,
                  Extension(w): Extension<Caller>,
                  Extension(auth): Extension<super::access::Access>,
                  Json(q): Json<Start>| async move {
                client(s, w).handle(Some((q, auth))).await
            },
        ),
    ))
}

impl Client {
    async fn access(&self) -> Result<(Place, Option<String>), Code> {
        let Self {
            service,
            session,
            who,
            ..
        } = self.clone();
        tokio::task::spawn_blocking(move || {
            if !matches!(who, Caller::Person { .. }) {
                return Err(Code::FORBIDDEN);
            }
            let place = service
                .place(who.clone(), &session, |o| &o.project_checks)
                .map_err(|_| Code::FORBIDDEN)?
                .ok_or(Code::NOT_FOUND)?;
            let worker = service
                .check_worker(&who, &session)
                .map_err(|_| Code::FORBIDDEN)?;
            Ok((place, worker))
        })
        .await
        .map_err(|_| Code::SERVICE_UNAVAILABLE)?
    }
    async fn ask(&self, place: &Place, action: CheckAction) -> Result<Value, Code> {
        self.peers
            .clone()
            .view(
                place.machine.clone(),
                self.session.clone(),
                CheckoutView::Checks {
                    root: place.root.clone(),
                    session: self.session.clone(),
                    action,
                },
            )
            .await
            .map_err(|_| Code::BAD_GATEWAY)
    }
    async fn handle(self, q: Option<(Start, super::access::Access)>) -> Reply {
        let (place, worker) = self.access().await?;
        let scope = serde_json::to_vec(&(
            self.boot,
            &self.session,
            &place.machine,
            &place.root,
            &worker,
        ))
        .unwrap();
        let prefix = format!("{:x}.", Sha256::digest(scope));
        let Some((q, auth)) = q else {
            let mut page = self.ask(&place, CheckAction::List).await?;
            if !review_page(&page) {
                return Err(Code::BAD_GATEWAY);
            }
            let epoch = page["epoch"].as_str().ok_or(Code::BAD_GATEWAY)?;
            page["epoch"] = json!(format!("{prefix}{epoch}"));
            page["allowed"] = json!(worker.is_some());
            page["runnable"] = json!(worker.is_some() && page["runnable"] == true);
            return Ok(Json(page));
        };
        let Some(worker) = worker else {
            return Err(Code::FORBIDDEN);
        };
        let Some(epoch) = q.epoch.strip_prefix(&prefix) else {
            return Ok(Json(
                json!({"status":"epoch_changed","reason":"Session or service changed. Inspect the outcome before starting a new check."}),
            ));
        };
        if q.operation.is_empty()
            || q.operation.len() > 128
            || !q
                .operation
                .bytes()
                .all(|c| c.is_ascii_alphanumeric() || c == b'-')
            || q.check.len() > 32
            || epoch.len() > 128
        {
            return Err(Code::BAD_REQUEST);
        }
        let action = CheckAction::Start {
            check: q.check.clone(),
            epoch: epoch.into(),
            operation: q.operation.clone(),
        };
        let answer = self.ask(&place, action).await?;
        match answer["status"].as_str() {
            Some("accepted")
                if answer["runId"] == q.operation
                    && answer["run"]["runId"] == q.operation
                    && answer["run"]["check"] == q.check
                    && answer["run"]["state"] == "running" =>
            {
                let ticket = answer["ticket"]
                    .as_str()
                    .ok_or(Code::BAD_GATEWAY)?
                    .to_owned();
                let operation = q.operation.clone();
                tokio::spawn(async move {
                    tokio::select! { _=auth.revoked()=>{}, _=self.renew(place,worker,operation,ticket)=>{} }
                });
                Ok(Json(json!({"status":"accepted","run":answer["run"]})))
            }
            Some("existing") if answer["runId"] == q.operation => {
                Ok(Json(json!({"status":"existing","runId":q.operation})))
            }
            Some(status @ ("refused" | "epoch_changed")) => Ok(Json(json!({
                "status":status,"reason":answer["reason"].as_str().unwrap_or("Inspect the outcome before starting a new check.")
            }))),
            _ => Err(Code::BAD_GATEWAY),
        }
    }
    async fn renew(self, place: Place, worker: String, operation: String, ticket: String) {
        for _ in 0..1801 {
            tokio::time::sleep(Duration::from_secs(1)).await;
            let Ok((p, Some(w))) = self.access().await else {
                break;
            };
            if w != worker || p.root != place.root || p.machine != place.machine {
                break;
            }
            let action = CheckAction::Renew {
                operation: operation.clone(),
                ticket: ticket.clone(),
            };
            if self.ask(&place, action).await.ok() != Some(Value::Bool(true)) {
                break;
            }
        }
    }
}

// Accept only the shapes the existing Review components consume.
fn review_page(page: &Value) -> bool {
    fn text(v: &Value, limit: usize) -> bool {
        v.as_str().is_some_and(|s| s.len() <= limit)
    }
    fn checked_id(v: &Value) -> bool {
        v.as_str().is_some_and(|s| {
            !s.is_empty()
                && s.len() <= 32
                && s.bytes()
                    .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == b'-')
        })
    }
    let (Some(list), Some(runs)) = (page["declared"].as_array(), page["runs"].as_array()) else {
        return false;
    };
    page["apiVersion"] == 1
        && page["runnable"].is_boolean()
        && text(&page["epoch"], 128)
        && list.len() <= 8
        && runs.len() <= 64
        && list.iter().all(|c| {
            checked_id(&c["id"])
                && (c["title"].is_null() || text(&c["title"], 200))
                && matches!(c["format"].as_str(), Some("cargo-json" | "tsc" | "lines"))
                && matches!(c["timeoutSeconds"].as_u64(), Some(1..=1800))
        })
        && runs.iter().all(|r| {
            checked_id(&r["check"])
                && text(&r["runId"], 128)
                && r["startedAtMs"].is_u64()
                && r["outputTruncated"].is_boolean()
                && r["truncated"].is_boolean()
                && matches!(
                    r["state"].as_str(),
                    Some("running" | "passed" | "failed" | "error" | "timed_out")
                )
                && (r["error"].is_null() || text(&r["error"], 2048))
                && r["diagnostics"].as_array().is_some_and(|rows| {
                    rows.len() <= 1000
                        && rows.iter().all(|d| {
                            text(&d["path"], 131072)
                                && d["line"].is_u64()
                                && d["column"].is_u64()
                                && text(&d["message"], 8000)
                                && (d["code"].is_null() || text(&d["code"], 131072))
                                && matches!(
                                    d["severity"].as_str(),
                                    Some("warning" | "error" | "note")
                                )
                        })
                })
        })
}
