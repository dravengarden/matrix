//! A person spends one banked reset of a Codex account. The rules are those of
//! the old service: the typed word, the grant that was shown, the spacing of
//! the provider, a record before anything leaves, and never a second try.
use super::*;
use axum::{
    extract::Path,
    http::HeaderMap,
    response::{IntoResponse, Response},
    routing::{get, post},
};
use login::Spent;
use rusqlite::{OptionalExtension, Transaction};
use serde_json::{Value, json};

/// The time that the old service waited for the answer of its Machine.
const ANSWER: Duration = Duration::from_secs(45);
const BUSY: u64 = 5_000;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(in crate::host) enum Reset {
    Ended(Spent),
    /// Nothing was sent. The provider has room for it after so many ms.
    Paced(u64),
}

/// One row for each grant, under a key that no person can have. The release
/// before keeps this table and does not read these rows.
fn row(credit: &str) -> String {
    format!("usage-reset\n{credit}")
}
fn note(tx: &Transaction<'_>, credit: &str, body: &Value) -> Result<()> {
    tx.execute(
        "INSERT INTO service_about_layout(owner,revision,request,body) VALUES(?,1,'',?)
         ON CONFLICT(owner) DO UPDATE SET revision=revision+1,body=excluded.body",
        (row(credit), body.to_string()),
    )?;
    Ok(())
}
/// How this grant ended before, unless surely nothing was spent. A row without
/// an end was cut off, so nobody knows. One read by the primary key.
fn ended(tx: &Transaction<'_>, label: &str, credit: &str) -> Result<Option<Spent>> {
    let body: Option<String> = tx
        .query_row(
            "SELECT body FROM service_about_layout WHERE owner=?",
            [row(credit)],
            |r| r.get(0),
        )
        .optional()?;
    let Some(body) = body else { return Ok(None) };
    let body: Value = serde_json::from_str(&body)?;
    Ok(match body["state"].as_str() {
        Some("unsent") => None,
        // Another account, or this one under its name from before.
        _ if body["account"] != label => Some(Spent::Unknown),
        Some("reset") => Some(Spent::Reset),
        Some("already_used") => Some(Spent::AlreadyUsed),
        _ => Some(Spent::Unknown),
    })
}

impl Quotas {
    /// When the provider takes the next question. The last one of this account
    /// counts like that of any other, only its longer interval does not.
    fn room(&self, at: u64) -> u64 {
        let paused = self.state.lock().unwrap().paused.get("codex").copied();
        self.routes
            .iter()
            .filter(|(_, r)| asks(r) && readable(r) == Some("codex"))
            .filter_map(|(other, _)| Some(self.pace(other)?.last + SPACING))
            .chain(paused)
            .max()
            .map_or(0, |free| free.saturating_sub(at))
    }

    /// One reset. It goes on when the person who confirmed it has left.
    pub(in crate::host) async fn reset(self: &Arc<Self>, label: &str, credit: String) -> Reset {
        let (this, label) = (self.clone(), self.named(label));
        tokio::spawn(async move { this.spend_one(label, credit).await })
            .await
            .unwrap_or(Reset::Ended(Spent::Unknown))
    }

    async fn spend_one(self: Arc<Self>, label: String, credit: String) -> Reset {
        let unsent = |code| Reset::Ended(Spent::Unsent(code));
        let Some(route) = self.routes.get(&label).cloned() else {
            return unsent("account_unavailable");
        };
        if let Err(code) = route
            .login()
            .ok_or("account_reset_unsupported")
            .and_then(login::Login::can_reset)
        {
            return unsent(code);
        }
        // A reading and a reset of one account never overlap, and two
        // browsers never spend two.
        if !self.state.lock().unwrap().busy.insert(label.clone()) {
            return Reset::Paced(BUSY);
        }
        let _busy = Busy(self.clone(), label.clone());
        let (this, name) = (self.clone(), label.clone());
        let started = tokio::task::spawn_blocking(move || {
            // A second press, another tab and the page's own repetition get the
            // end that is known. They never send this grant again.
            if let Some(end) = this.db.read_with(|tx| ended(tx, &name, &credit))? {
                return Ok(Err(Reset::Ended(end)));
            }
            let at = now();
            let wait = this.room(at);
            if wait > 0 {
                return Ok(Err(Reset::Paced(wait)));
            }
            let key = key()?;
            let body = json!({"credit":credit,"account":name,"key":key,"state":"started","at":at});
            // Without this record nothing is sent.
            let before = this.db.write_with(|tx| {
                let before = ended(tx, &name, &credit)?;
                if before.is_none() {
                    note(tx, &credit, &body)?;
                    quota::charge(tx, &name, at)?;
                }
                Ok(before)
            })?;
            if let Some(end) = before {
                return Ok(Err(Reset::Ended(end)));
            }
            let order = login::ResetOrder { credit, key };
            // Nothing left from a Machine that could not be asked. Once it
            // left, no other one is tried.
            let sent = this
                .ordered(&name)
                .iter()
                .find_map(|place| (this.spend)(place, &order).ok());
            anyhow::Ok(Ok((order, body, sent)))
        })
        .await;
        let (order, mut body, sent) = match started {
            Ok(Ok(Ok(started))) => started,
            Ok(Ok(Err(end))) => return end,
            Ok(Err(_)) => return unsent("unavailable"),
            Err(_) => return Reset::Ended(Spent::Unknown),
        };
        let spent = match sent {
            None => Spent::Unsent("machine_unavailable"),
            Some(answer) => match tokio::time::timeout(ANSWER, answer).await {
                Ok(Ok(spent)) => spent,
                _ => Spent::Unknown,
            },
        };
        body["state"] = match spent {
            Spent::Reset => "reset".into(),
            Spent::AlreadyUsed => "already_used".into(),
            Spent::Unsent(code) => {
                body["why"] = code.into();
                "unsent".into()
            }
            Spent::Unknown => "unknown".into(),
        };
        if !matches!(spent, Spent::Unsent(_)) {
            // What was left is not known any more, until the next reading.
            for (_, place) in places(&self.routes, &label) {
                if let Some(login) = place.login() {
                    login.forget_resets();
                }
            }
        }
        let db = self.db.clone();
        let end = tokio::task::spawn_blocking(move || {
            body["ended"] = now().into();
            db.write_with(|tx| note(tx, &order.credit, &body))
        });
        // The answer is true also when its end could not be written. The
        // record then says that it started, which is never "not spent".
        let _ = end.await;
        Reset::Ended(spent)
    }

    pub(in crate::host) fn resets(&self) -> Value {
        let mut rows = serde_json::Map::new();
        for (label, route) in &self.routes {
            if !asks(route) || readable(route) != Some("codex") {
                continue;
            }
            let Some(login) = route.login() else { continue };
            let left = places(&self.routes, label)
                .into_iter()
                .filter_map(|(_, r)| r.login()?.resets())
                .max_by_key(|left| left["read_ms"].as_u64());
            let why = login.can_reset().err();
            rows.insert(label.clone(), json!({"left":left,"why":why}));
        }
        json!({ "accounts": rows })
    }
}

fn key() -> Result<String> {
    let mut id = [0; 16];
    getrandom::fill(&mut id).map_err(|_| anyhow::anyhow!("randomness unavailable"))?;
    Ok(format!("matrix-reset-{:032x}", u128::from_be_bytes(id)))
}

#[derive(serde::Deserialize)]
#[serde(deny_unknown_fields)]
struct Confirmed {
    confirm: String,
    expected_credit_id: String,
}

fn answer(status: StatusCode, body: Value) -> Response {
    let fresh = [(axum::http::header::CACHE_CONTROL, "no-store")];
    (status, fresh, Json(body)).into_response()
}

impl Reset {
    fn response(self, credit: &str) -> Response {
        // The page takes only the grant that it confirmed for a success.
        let spent = |outcome: &str| {
            answer(
                StatusCode::OK,
                json!({"outcome":outcome,"credit_id":credit}),
            )
        };
        let code = match self {
            Self::Ended(Spent::Reset) => return spent("reset"),
            Self::Ended(Spent::AlreadyUsed) => return spent("already_used"),
            Self::Paced(ms) => {
                let error = json!({"code":"usage_reset_paced","retry_after_ms":ms});
                return answer(StatusCode::TOO_MANY_REQUESTS, json!({ "error": error }));
            }
            Self::Ended(Spent::Unknown) => "reset_outcome_unknown",
            Self::Ended(Spent::Unsent(code)) => code,
        };
        // 422 alone says that surely nothing was spent.
        let status = if code == "reset_outcome_unknown" {
            StatusCode::CONFLICT
        } else {
            StatusCode::UNPROCESSABLE_ENTITY
        };
        answer(status, json!({"error":{"code":code}}))
    }
}

pub(in crate::host::storage) fn routes(quotas: Arc<Quotas>) -> Router {
    let shown = quotas.clone();
    Router::new()
        .route(
            "/v1/settings/resets",
            get(move |Extension(caller): Extension<Caller>| async move {
                if !matches!(caller, Caller::Person { .. }) {
                    return Err(StatusCode::FORBIDDEN);
                }
                Ok(answer(StatusCode::OK, shown.resets()))
            }),
        )
        .route(
            "/v1/settings/resets/{label}",
            post(
                move |Extension(caller): Extension<Caller>,
                      Extension(auth): Extension<signin::SignIn>,
                      Path(label): Path<String>,
                      headers: HeaderMap,
                      Json(asked): Json<Confirmed>| async move {
                    let Caller::Person { subject } = caller else {
                        return Err(StatusCode::FORBIDDEN);
                    };
                    // A browser of this person, and no token of a program.
                    tokio::task::spawn_blocking(move || {
                        auth.browser_edit(&headers, &subject, |_| ())
                    })
                    .await
                    .map_err(|_| StatusCode::SERVICE_UNAVAILABLE)??;
                    let refused = if asked.confirm != "confirm" {
                        Some("reset_confirmation_required")
                    } else if !login::reset_credit(&asked.expected_credit_id) {
                        Some("reset_credit_invalid")
                    } else {
                        None
                    };
                    Ok(match refused {
                        Some(code) => Reset::Ended(Spent::Unsent(code)).response(""),
                        None => {
                            let credit = asked.expected_credit_id;
                            let end = quotas.reset(&label, credit.clone()).await;
                            end.response(&credit)
                        }
                    })
                },
            ),
        )
}
