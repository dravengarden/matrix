//! Whether agents may start sessions with an account, for the settings of a
//! person. Accounts whose provider is closed for agents here stay that way.
use super::{Config, Route};
use crate::{
    http::Caller,
    join::agent_use::{self, Choices, Edit, Use},
};
use axum::{
    Extension, Json, Router,
    http::{HeaderMap, StatusCode as Code, header},
    response::{IntoResponse, Response},
    routing::get,
};
use ledger::Journal;
use serde_json::{Value, json};
use std::{collections::BTreeMap, sync::Arc};

/// Each account, and whether an agent can use its provider at all.
type Accounts = Arc<BTreeMap<String, bool>>;

pub(super) fn enabled(cfg: &Config, db: &Journal) -> bool {
    cfg.settings_agents && cfg.settings_providers && !db.needs_review()
}

fn shown(accounts: &Accounts, choices: &Choices) -> Value {
    let rows: BTreeMap<_, _> = accounts
        .iter()
        .map(|(name, open)| {
            let value = if *open { choices.of(name) } else { Use::Deny };
            (name, json!({"use": value, "closed": !open}))
        })
        .collect();
    json!({"revision": choices.revision, "accounts": rows})
}

fn answer(status: Code, body: Value) -> Response {
    (status, [(header::CACHE_CONTROL, "no-store")], Json(body)).into_response()
}
fn refuse(status: Code, code: &str) -> Response {
    answer(status, json!({"error":{"code":code}}))
}

pub(super) fn routes(cfg: &Config, all: &BTreeMap<String, Route>, db: Journal) -> Router {
    if !enabled(cfg, &db) {
        return Router::new();
    }
    let accounts: Accounts = Arc::new(
        all.iter()
            .filter_map(|(scope, r)| {
                // A choice belongs to an account, not to one of its Machines.
                let a = r.account.as_ref().filter(|a| !a.another_place(scope))?;
                let open = (!a.provider.starts_with("claude") || a.provider == "claude-code")
                    && !r.service.person_only_account(&a.provider);
                Some((scope.clone(), open))
            })
            .collect(),
    );
    let (reader, listed) = (db.clone(), accounts.clone());
    Router::new().route(
        "/v1/settings/agent-use",
        get(move |Extension(caller): Extension<Caller>| async move {
            let Caller::Person { subject } = caller else {
                return Err(Code::FORBIDDEN);
            };
            let choices =
                tasks::blocking(move || reader.read_with(|tx| agent_use::read(tx, &subject)))
                    .await
                    .ok()
                    .and_then(Result::ok)
                    .ok_or(Code::SERVICE_UNAVAILABLE)?;
            Ok(answer(Code::OK, shown(&listed, &choices)))
        })
        .put(
            move |Extension(caller): Extension<Caller>,
                  Extension(auth): Extension<signin::SignIn>,
                  headers: HeaderMap,
                  Json(edit): Json<Edit>| async move {
                let Caller::Person { subject } = caller else {
                    return Err(Code::FORBIDDEN);
                };
                match accounts.get(&edit.account) {
                    None => return Ok(refuse(Code::UNPROCESSABLE_ENTITY, "account_not_found")),
                    Some(false) => {
                        return Ok(refuse(Code::UNPROCESSABLE_ENTITY, "account_unavailable"));
                    }
                    Some(true) => {}
                }
                // The old service asks for the person here, not for a fresh sign-in.
                let result = tasks::blocking(move || {
                    auth.browser_edit(&headers, &subject, |_| {
                        db.write_with(|tx| agent_use::change(tx, &subject, &edit))
                    })
                })
                .await
                .map_err(|_| Code::SERVICE_UNAVAILABLE)??
                .map_err(|_| Code::SERVICE_UNAVAILABLE)?;
                Ok(match result {
                    Ok(choices) => answer(Code::OK, shown(&accounts, &choices)),
                    Err("revision_conflict") => refuse(Code::CONFLICT, "revision_conflict"),
                    Err(code) => refuse(Code::UNPROCESSABLE_ENTITY, code),
                })
            },
        ),
    )
}
