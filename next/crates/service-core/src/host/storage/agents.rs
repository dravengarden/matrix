use super::*;
use crate::host::everyday::Everyday;
use crate::{
    http::Caller,
    join::{agent_defaults, memory::Defaults},
    preferences::{AgentCatalog, AgentPolicy},
};
use axum::{Extension, Json, Router, http::StatusCode as Code, routing::put};
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
pub(super) struct Settings {
    providers: [bool; 3],
    open: u32,
    routing: bool,
}
const PROVIDERS: [&str; 3] = ["codex", "antigravity", "claude-code"];

pub(super) fn settings(cfg: &Config, routes: &BTreeMap<String, Route>) -> Option<Settings> {
    cfg.settings_agents.then(|| Settings {
        routing: cfg.review_routing,
        providers: PROVIDERS.map(|p| {
            routes.values().any(|r| {
                r.account
                    .as_ref()
                    .is_some_and(|a| a.provider == p && !r.service.person_only_account(p))
            })
        }),
        open: cfg
            .agent_calls
            .filter(|p| p.mode != super::super::calls::Mode::List)
            .map_or(0, |p| p.limits.open),
    })
}
impl Settings {
    pub(super) fn catalog(
        self,
        live: &Everyday,
        memory: &Defaults,
        db: &Journal,
        owner: &str,
    ) -> Result<serde_json::Value> {
        db.read_with(|tx| {
            let mut policies = Vec::new();
            for (p, present) in PROVIDERS.into_iter().zip(self.providers) {
                if present {
                    policies.push(memory.read(tx, owner, p)?);
                }
            }
            Ok(serde_json::to_value(AgentCatalog {
                policies,
                open: live.open_calls(self.open).into(),
                enabled: self.open > 0,
            })?)
        })
    }

    /// Where the memory switches come from, by provider. It stands beside the
    /// catalog: a page that is open already refuses an unknown field in it.
    pub(super) fn memory_origin(
        self,
        memory: &Defaults,
        db: &Journal,
        owner: &str,
    ) -> Result<serde_json::Map<String, serde_json::Value>> {
        db.read_with(|tx| {
            let mut all = serde_json::Map::new();
            for (p, present) in PROVIDERS.into_iter().zip(self.providers) {
                if present && let Some(origin) = memory.origin(tx, owner, p)? {
                    all.insert(p.into(), origin);
                }
            }
            Ok(all)
        })
    }
}
/// The rule that refused an edit, in the fixed words of the session's tools.
fn refusal(why: agent_defaults::Refused) -> (Code, &'static str) {
    match why {
        agent_defaults::Refused::Recent => (Code::PRECONDITION_REQUIRED, "recent sign-in required"),
        agent_defaults::Refused::Stale => (Code::CONFLICT, "stale settings"),
        agent_defaults::Refused::Invalid => (Code::CONFLICT, "invalid settings"),
    }
}

pub(super) fn routes(cfg: &Config, all: &BTreeMap<String, Route>, db: Journal) -> Router {
    let memory = cfg.session_memory;
    let Some(s) = settings(cfg, all).filter(|s| s.open > 0) else {
        return Router::new();
    };
    let live = cfg.everyday.clone();
    let standing = cfg.memory_defaults();
    Router::new().route(
        "/v1/settings/agent-defaults",
        put(
            move |Extension(caller): Extension<Caller>,
                  Extension(auth): Extension<signin::SignIn>,
                  headers: axum::http::HeaderMap,
                  Json(row): Json<AgentPolicy>| {
                let open = live.open_calls(s.open);
                let standing = standing.clone();
                async move {
                    let Caller::Person { subject } = caller else {
                        return Err((Code::FORBIDDEN, ""));
                    };
                    let allowed = move |name: &str| {
                        PROVIDERS
                            .into_iter()
                            .zip(s.providers)
                            .any(|(p, on)| on && p == name)
                    };
                    if !s.routing
                        && row.settings.as_ref().is_some_and(|v| {
                            v.codex_preset.is_some()
                                || v.antigravity_preset.is_some()
                                || v.claude_preset.is_some()
                        })
                    {
                        return Err((Code::UNPROCESSABLE_ENTITY, ""));
                    }
                    if !allowed(&row.provider)
                        || (!memory && (row.memory_tools.is_some() || row.memory_recall.is_some()))
                        || row
                            .settings
                            .as_ref()
                            .is_some_and(|v| v.targets.iter().any(|p| !allowed(p)))
                    {
                        return Err((Code::UNPROCESSABLE_ENTITY, ""));
                    }
                    tokio::task::spawn_blocking(move || {
                        let offered: Vec<_> =
                            PROVIDERS.into_iter().filter(|p| allowed(p)).collect();
                        auth.browser_edit(&headers, &subject, |recent| {
                            db.write_with(|tx| {
                                agent_defaults::change(
                                    tx,
                                    &standing,
                                    &subject,
                                    row,
                                    open,
                                    &offered,
                                    recent(),
                                )
                            })
                        })
                    })
                    .await
                    .map_err(|_| (Code::SERVICE_UNAVAILABLE, ""))?
                    .map_err(|code| (code, ""))?
                    .map_err(|_| (Code::SERVICE_UNAVAILABLE, ""))?
                    .map(Json)
                    .map_err(refusal)
                }
            },
        ),
    )
}

pub(super) fn profiles(cfg: &Config, all: &BTreeMap<String, Route>, db: Journal) -> Result<Router> {
    use crate::join::profiles;
    if !cfg.agent_profiles || db.needs_review() {
        return Ok(Router::new());
    }
    ensure!(cfg.settings_agents, "agent profiles require agent settings");
    let accounts: profiles::Accounts = all
        .values()
        .filter_map(|r| {
            // An agent belongs to an account, not to one of its Machines.
            let a = r.account.as_ref().filter(|a| !a.another_place(&r.scope))?;
            (a.fresh()
                || matches!(
                    a.provider.as_str(),
                    "codex"
                        | "antigravity"
                        | "grok"
                        | "codex-deepseek"
                        | "deepseek-harness"
                        | "matrix-pi-deepseek"
                        | "claude-deepseek"
                        | "matrix-pi-openai"
                ))
            .then(|| (a.provider.clone(), r.scope.clone()))
        })
        .collect();
    db.write_with(|tx| profiles::seed(tx, &cfg.signin.owner, &accounts))?;
    let options = cfg.session_options;
    Ok(Router::new().route(
        "/v1/settings/agents",
        axum::routing::post(
            move |Extension(who): Extension<Caller>,
                  Extension(auth): Extension<signin::SignIn>,
                  headers: axum::http::HeaderMap,
                  Json(q): Json<profiles::Mutation>| async move {
                let Caller::Person { subject } = who else {
                    return Err(Code::FORBIDDEN);
                };
                let result = tokio::task::spawn_blocking(move || {
                    auth.browser_edit(&headers, &subject, |recent| {
                        db.write_with(|tx| {
                            profiles::edit(tx, &subject, q, &accounts, options, recent())
                        })
                    })
                })
                .await
                .map_err(|_| Code::SERVICE_UNAVAILABLE)??;
                result
                    .map_err(|_| Code::CONFLICT)?
                    .map(Json)
                    .ok_or(Code::PRECONDITION_REQUIRED)
            },
        ),
    ))
}
