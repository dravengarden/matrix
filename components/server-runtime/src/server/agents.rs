//! Agent selectors resolve into ordinary Provider inputs before admission.
use super::automations::ledger::Rebind;
use super::*;
use crate::store::{
    provider_accounts::Registry,
    reader_floor::{Agent, AgentRevision},
};
use anyhow::{Result, ensure};
use cowboy_provider_sdk::{ConfigurationPreset, ProviderManifest, backend::legacy_backend};
use serde_json::{Value, json};

const AUTOMATION_MODEL_NOTE: &str = "automations use the runtime default model";
pub mod calls;
mod card_index;
pub use card_index::card_decisions;
mod catalog;
pub mod initiated;
pub mod policy;
mod resolve;
pub mod resources;
pub use initiated::{CallerKind, Refusal, agent_initiated_allowed, creation_refusal};
pub use resolve::{Binding, legacy, resolve, resolve_pinned};
pub(super) use resolve::{persist, prepare_session, stage_target, staged_binding};
mod defaults;
mod migration;
mod named_preset;
mod replace;
#[cfg(test)]
pub(in crate::server) use replace::tests::adopt_approved;
pub mod routes;
mod stable;
pub use migration::startup;
pub use named_preset::{named_preset, untouched};

pub fn routes() -> Router<Arc<AppState>> {
    Router::new()
        .route("/api/agent-routes/{id}", axum::routing::put(routes::save))
        .route("/api/agents", get(list).post(create))
        .route(
            "/api/agent-resources",
            get(resources::cards).post(resources::append),
        )
        .route(
            "/api/agents/placement",
            post(session_api::placement_preview),
        )
        .route("/api/agents/options", get(options))
        .route("/api/agents/migration-report", get(report))
        .route("/api/agents/{id}", get(one).patch(patch))
        .route("/api/agents/{id}/resources", post(policy::adopt))
        .route("/api/policy-profiles/{id}/revisions", post(policy::narrow))
        .route("/api/agents/{id}/duplicate", post(duplicate))
        .route("/api/agents/{id}/archive", post(archive))
        .route("/api/agents/{id}/slug", post(stable::rename))
        .route("/api/agents/{id}/replace", post(replace::replace))
        .layer(axum::Extension(
            Arc::new(preferences::Challenges::default()),
        ))
}

fn store(state: &AppState) -> Result<&Store> {
    state.store.as_ref().context("unavailable")
}

pub(super) fn refusal<E: std::fmt::Display>(code: &'static str) -> impl FnOnce(E) -> &'static str {
    move |error| {
        tracing::debug!(%error,code,"Agent resolution refused");
        code
    }
}

fn response(result: Result<Value>) -> Response {
    match result {
        Ok(v) => Json(v).into_response(),
        Err(e) => {
            let message = e.to_string();
            let (status, code) = match message.as_str() {
                "agent_identity_fixed"
                | "identity_handle_required"
                | "duplicate_agent"
                | "slug_conflict"
                | "agent_in_use" => (StatusCode::CONFLICT, message.as_str()),
                "agent_not_found" => (StatusCode::NOT_FOUND, "agent_not_found"),
                "agent_conflict"
                | "resource_conflict"
                | "explicit_profile_adoption_required"
                | "profile_unavailable" => (StatusCode::CONFLICT, message.as_str()),
                "unavailable" => (StatusCode::SERVICE_UNAVAILABLE, "unavailable"),
                _ => (StatusCode::BAD_REQUEST, "invalid_agent"),
            };
            (status, Json(json!({"error":{"code":code}}))).into_response()
        }
    }
}

pub async fn read(state: &AppState, owner: &str, id: Option<&str>) -> Result<Value> {
    let db = store(state)?;
    let registry = db.provider_accounts(owner).await?;
    let generated: BTreeSet<_> = db.generated_agent_ids(owner).await?.into_iter().collect();
    let rows = db.agents(owner).await?;
    let mut primary = BTreeMap::new();
    for (key, a) in &rows {
        let d = &a.definition;
        if !a.archived
            && let Some(preset) = defaults::default_preset(state, d)
            && catalog::preset(d) == Some(&preset)
        {
            let group = (d.backend_id.clone(), d.account_id.clone());
            if generated.contains(key) || !primary.contains_key(&group) {
                primary.insert(group, key.clone());
            }
        }
    }
    let mut agents = vec![];
    for (key, mut a) in rows {
        if (id.is_none() && a.alias_of.is_some()) || id.is_some_and(|wanted| wanted != key) {
            continue;
        }
        let generated = generated.contains(&key);
        if generated {
            defaults::interactive(&mut a);
        }
        let mut row = view(state, owner, &registry, &key, &a).await;
        let d = &a.definition;
        if generated
            && let Some(parent) = primary
                .get(&(d.backend_id.clone(), d.account_id.clone()))
                .filter(|parent| **parent != key)
        {
            row["variant_of"] = json!(parent);
        }
        if id.is_some() {
            return Ok(row);
        }
        agents.push(row);
    }
    ensure!(id.is_none(), "agent_not_found");
    Ok(json!({"agents":agents,"automation_model_note":AUTOMATION_MODEL_NOTE}))
}

/// Preserve independent availability and caller-policy evidence. A
/// presentation-only denial must not erase a missing dependency.
pub async fn card_candidates(
    state: &AppState,
    owner: &str,
    registry: &Registry,
    ids: &[String],
    pins: &std::collections::BTreeMap<String, i64>,
    overrides: &Value,
) -> Result<Vec<Value>> {
    let db = store(state)?;
    let mut rows = Vec::new();
    for id in ids {
        let Some(agent) = db
            .agent_at_revision(owner, id, pins.get(id).copied())
            .await?
        else {
            continue;
        };
        let mut row = view(state, owner, registry, id, &agent).await;
        // Query and point reads hash the same bounded, public Card fields.
        let d = &agent.definition;
        row["definition"] = serde_json::from_str(&crate::store::portolan::agent_index_projection(
            id,
            &agent.name,
            &d.tools,
            &d.skills,
            &d.model,
            &d.effort,
        )?)?;
        if !registry
            .accounts
            .iter()
            .any(|a| a.id.as_str() == agent.definition.account_id)
        {
            row["account_id"] = Value::Null;
        }
        if !overrides.is_null()
            && resolve::narrow(state, &agent.definition, overrides, false).is_err()
        {
            row["usable"] = json!(false);
        }
        rows.push(row);
    }
    Ok(rows)
}

async fn view(state: &AppState, owner: &str, registry: &Registry, id: &str, a: &Agent) -> Value {
    let d = &a.definition;
    let label = registry
        .accounts
        .iter()
        .find(|m| m.id.as_str() == d.account_id)
        .map(|m| &m.label);
    let reason = if a.archived {
        Some("archived")
    } else {
        catalog::admit_pinned(&state.accounts, registry, d)
            .await
            .err()
    };
    let pin = catalog::provider(&state.accounts, &d.backend_id)
        .ok()
        .and_then(|provider| state.supervisor.single_allowed_runtime_machine(&provider));
    // Whether sessions and calls that an agent starts may use this Agent's
    // Account (`req-ap7s01`); owner-started use is never affected.
    let agent_initiated = match (
        catalog::provider(&state.accounts, &d.backend_id),
        d.account_id.parse(),
    ) {
        (Ok(provider), Ok(account)) => {
            initiated::effective_use(&state.accounts, owner, &provider, &account).await
                == crate::store::provider_accounts::agent_use::AgentInitiatedUse::Allow
        }
        _ => false,
    };
    let mut v = json!({"slug":a.slug,"alias_of":a.alias_of,"agent_initiated":agent_initiated,"runtime_machine_pin":pin,"preset":catalog::preset(d),"id":id,"name":a.name,"revision":a.current_revision,"runtime":d.runtime,"backend":d.backend_id,
        "account_id":d.account_id,"account_label":label,"model":d.model,"effort":d.effort,
        "allow_session_override":d.override_policy.get("allow_session_override")==Some(&Value::Bool(true)),
        "archived":a.archived,"usable":reason.is_none(),"automation_model_note":AUTOMATION_MODEL_NOTE});
    if let Some(code) = reason {
        v["unusable_reason"] = json!(code);
    }
    v
}

type Auth = Extension<AuthenticatedProductRequest>;
type Server = State<Arc<AppState>>;

/// Agent-facing candidate hints: an Agent on an owner-started-only Account is
/// not a candidate for a caller that is not a person. Owners keep the complete
/// list (with the "Owner-started only" badge).
fn for_caller(value: &mut Value, person: bool) {
    if person {
        return;
    }
    let mut rows: Vec<&mut Value> = match value.get_mut("agents").and_then(Value::as_array_mut) {
        Some(rows) => rows.iter_mut().collect(),
        None => vec![value],
    };
    for row in &mut rows {
        if row["agent_initiated"] == false {
            row["usable"] = json!(false);
            row["unusable_reason"] = json!(initiated::DENIED);
        }
    }
}

pub async fn list(State(s): Server, Extension(a): Auth) -> Response {
    let person = a.is_person();
    let result = read(&s, &a.principal.user_id, None).await;
    response(result.map(|mut v| {
        for_caller(&mut v, person);
        v
    }))
}
pub async fn one(State(s): Server, Extension(a): Auth, Path(id): Path<String>) -> Response {
    let person = a.is_person();
    let result = read(&s, &a.principal.user_id, Some(&id)).await;
    response(result.map(|mut v| {
        for_caller(&mut v, person);
        v
    }))
}
async fn options(State(s): Server, Extension(a): Auth) -> Response {
    response(catalog::options(&s, &a.principal.user_id).await)
}
async fn report(State(s): Server, Extension(a): Auth) -> Response {
    response(migration::report(&s, &a.principal.user_id).await)
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
#[derive(serde::Serialize)]
struct Fields {
    name: String,
    runtime: String,
    backend: String,
    account_id: String,
    model: Value,
    effort: Value,
    #[serde(default)]
    allow_session_override: bool,
}

enum Change {
    Create(Fields),
    #[cfg(test)]
    Patch(String, Value),
    Duplicate(String, String),
    Archive(String, i64),
}

async fn write(state: &AppState, auth: &AuthenticatedProductRequest, change: Change) -> Response {
    if let Some(r) = auth.account_write_refusal() {
        return r;
    }
    response(mutate(state, &auth.principal.user_id, change).await)
}

async fn mutate(state: &AppState, owner: &str, change: Change) -> Result<Value> {
    let db = store(state)?;
    let id = match change {
        Change::Create(f) => {
            let d = catalog::definition(state, &f, None)?;
            catalog::admit(&state.accounts, owner, &d)
                .await
                .map_err(anyhow::Error::msg)?;
            db.create_stable_agent(owner, &f.name, &d).await?
        }
        Change::Duplicate(id, name) => {
            let a = db.agent(owner, &id).await?.context("agent_not_found")?;
            catalog::admit(&state.accounts, owner, &a.definition)
                .await
                .map_err(anyhow::Error::msg)?;
            db.create_stable_agent(owner, &name, &a.definition).await?
        }
        Change::Archive(id, expected) => {
            let _order = state
                .hub
                .ordered_folder_change()
                .await
                .map_err(anyhow::Error::msg)?;
            let a = db.agent(owner, &id).await?.context("agent_not_found")?;
            db.revise_agent(owner, &id, expected, &a.name, &a.definition, true)
                .await?;
            id
        }
        #[cfg(test)]
        Change::Patch(id, mut patch) => {
            let plan = patch_fields(state, owner, &id, &mut patch).await?;
            return commit_patch(state, owner, &id, &plan).await;
        }
    };
    read(state, owner, Some(&id)).await
}

type PatchPlan = (Agent, Fields, AgentRevision, String);

async fn commit_patch(state: &AppState, owner: &str, id: &str, plan: &PatchPlan) -> Result<Value> {
    let db = store(state)?;
    let (a, f, next, provider) = plan;
    let mut staged = None;
    let expected = a.current_revision;
    let d = &a.definition;
    if automation_changed(d, next) {
        let binding = Binding {
            pair: None,
            route: None,
            alias: None,
            id: id.to_owned(),
            revision: expected.checked_add(1).context("agent_conflict")?,
            pin: state
                .supervisor
                .single_allowed_runtime_machine(provider)
                .map(str::to_owned),
            provider: provider.clone(),
            account: next.account_id.parse().map_err(anyhow::Error::msg)?,
            preset: None,
        };
        let plans = automations::api::agent_binding::restage_plans(state, owner, &binding).await?;
        let save = async |private: Vec<_>, ids| {
            db.revise_bound_agent(owner, id, expected, &f.name, next, &private)
                .await?;
            Ok(ids)
        };
        staged = Some(match state.automations.ledger_or_none()? {
            Some(ledger) => {
                let from = Rebind {
                    source: id,
                    selected: None,
                    expected: None,
                };
                let agent = (id, binding.revision, next);
                ledger.restage(owner, from, agent, &plans, save).await?
            }
            None => save(vec![], vec![]).await?,
        });
    } else {
        db.revise_agent(owner, id, expected, &f.name, next, false)
            .await?;
    }
    let mut result = read(state, owner, Some(id)).await?;
    if let Some(ids) = staged {
        result["staged_automation_revisions"] = json!(ids);
    }
    Ok(result)
}

fn automation_changed(old: &AgentRevision, new: &AgentRevision) -> bool {
    old.runtime != new.runtime
        || old.backend_id != new.backend_id
        || old.account_id != new.account_id
        || old.placement != new.placement
        || old.tools != new.tools
        || old.mcp_bindings != new.mcp_bindings
        || old.skills != new.skills
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Name {
    name: String,
}
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Expected {
    expected_revision: i64,
}

async fn create(State(s): Server, Extension(a): Auth, Json(f): Json<Fields>) -> Response {
    write(&s, &a, Change::Create(f)).await
}
async fn patch_fields(
    state: &AppState,
    owner: &str,
    id: &str,
    patch: &mut Value,
) -> Result<PatchPlan> {
    let db = store(state)?;
    let a = db.agent(owner, id).await?.context("agent_not_found")?;
    let updates = patch.as_object_mut().context("invalid_agent")?;
    let expected = updates
        .remove("expected_revision")
        .and_then(|v| v.as_i64())
        .context("missing_revision")?;
    ensure!(expected == a.current_revision, "agent_conflict");
    ensure!(!a.archived, "agent_conflict");
    let d = &a.definition;
    let mut fields = json!({"name":a.name,"runtime":d.runtime,"backend":d.backend_id,"account_id":d.account_id,"model":d.model,
                "effort":d.effort,"allow_session_override":d.override_policy.get("allow_session_override")==Some(&Value::Bool(true))});
    fields.as_object_mut().unwrap().append(updates);
    let f: Fields = serde_json::from_value(fields)?;
    ensure!(
        f.runtime == d.runtime && f.account_id == d.account_id,
        "agent_identity_fixed"
    );
    let preset = (f.backend == d.backend_id && f.model == d.model && f.effort == d.effort)
        .then(|| catalog::preset(d))
        .flatten();
    let mut next = catalog::definition(state, &f, preset)?;
    for (key, value) in &d.override_policy {
        if !matches!(key.as_str(), "preset" | "allow_session_override") {
            next.override_policy.insert(key.clone(), value.clone());
        }
    }
    // A partial form edit cannot discard restrictions outside the form.
    next.tools.clone_from(&d.tools);
    next.mcp_bindings.clone_from(&d.mcp_bindings);
    next.skills.clone_from(&d.skills);
    next.placement.clone_from(&d.placement);
    next.roles.clone_from(&d.roles);
    next.budgets.clone_from(&d.budgets);
    next.concurrency = d.concurrency;
    next.unattended_eligible = d.unattended_eligible;
    let provider = catalog::admit(&state.accounts, owner, &next)
        .await
        .map_err(anyhow::Error::msg)?;

    Ok((a, f, next, provider))
}

struct PatchApproval {
    digest: String,
    registry: i64,
    admission: i64,
}

impl PatchApproval {
    fn bind(&self, request: &mut crate::store::portolan::authorization::Request) {
        request.registry_revision = Some(self.registry);
        request.purpose = crate::store::portolan::authorization::Purpose::AgentPatch {
            admission_revision: self.admission,
        };
    }
}

async fn patch_approval(
    state: &AppState,
    owner: &str,
    id: &str,
    plan: &PatchPlan,
) -> Result<PatchApproval> {
    let (before, fields, next, _) = plan;
    let registry = store(state)?.provider_accounts(owner).await?;
    let account = registry
        .accounts
        .iter()
        .find(|a| a.id.as_str() == next.account_id && a.available())
        .context("agent_conflict")?;
    let admission = account.admission_revision.unwrap_or(registry.revision);
    let policy = blueprint_admission(state, owner, next).await?;
    let digest = crate::managed_calls::canonical_digest(&json!([
        "agent-update",
        owner,
        id,
        before.current_revision,
        fields,
        policy,
        registry.revision,
        admission
    ]));
    Ok(PatchApproval {
        digest,
        registry: registry.revision,
        admission,
    })
}

async fn patch(
    State(s): Server,
    Extension(a): Auth,
    Path(id): Path<String>,
    Extension(challenges): Extension<Arc<preferences::Challenges>>,
    peer: Option<Extension<axum::extract::ConnectInfo<std::net::SocketAddr>>>,
    Json(mut v): Json<Value>,
) -> Response {
    if let Some(r) = a.account_write_refusal() {
        return r;
    }
    let step = v.as_object_mut().and_then(|o| o.remove("step_up"));
    let owner = &a.principal.user_id;
    let plan = match patch_fields(&s, owner, &id, &mut v).await {
        Ok(p) => p,
        Err(e) => return response(Err(e)),
    };
    let (before, _, next, _) = &plan;
    let work = commit_patch(&s, owner, &id, &plan);
    if !crate::store::agents::stable::requires_approval(&before.definition, next) {
        return response(work.await);
    }
    let Some(step) = step.and_then(|s| serde_json::from_value(s).ok()) else {
        return (
            StatusCode::PRECONDITION_REQUIRED,
            Json(json!({"error":{"code":"step_up_required"}})),
        )
            .into_response();
    };
    let approved = match patch_approval(&s, owner, &id, &plan).await {
        Ok(policy) => policy,
        Err(e) => return response(Err(e)),
    };
    match replace::approval(
        &s,
        &a,
        &challenges,
        peer,
        &approved.digest,
        &step,
        preferences::step_up::V4Operation::AgentPatch { agent: &id },
    )
    .await
    {
        Ok(mut approval) => {
            approved.bind(&mut approval);
            response(crate::store::portolan::authorization::authorized(approval, work).await)
        }
        Err(reply) => *reply,
    }
}
async fn duplicate(
    State(s): Server,
    Extension(a): Auth,
    Path(id): Path<String>,
    Json(v): Json<Name>,
) -> Response {
    write(&s, &a, Change::Duplicate(id, v.name)).await
}
async fn archive(
    State(s): Server,
    Extension(a): Auth,
    Path(id): Path<String>,
    Json(v): Json<Expected>,
) -> Response {
    write(&s, &a, Change::Archive(id, v.expected_revision)).await
}

#[cfg(any(test, feature = "test-support"))]
pub mod tests_support;

#[cfg(test)]
#[path = "agents_tests.rs"]
pub(in crate::server) mod tests;

#[cfg(test)]
#[path = "agents_conformance.rs"]
mod conformance;

pub fn blueprint_defaults(
    state: &AppState,
    current: &AgentRevision,
    fields: &Value,
) -> Result<AgentRevision> {
    let mut d = current.clone();
    d.model = fields.get("model").unwrap_or(&current.model).clone();
    d.effort = fields.get("effort").unwrap_or(&current.effort).clone();
    if d.model != current.model || d.effort != current.effort {
        let f = Fields {
            name: String::new(),
            runtime: d.runtime.clone(),
            backend: d.backend_id.clone(),
            account_id: d.account_id.clone(),
            model: d.model.clone(),
            effort: d.effort.clone(),
            allow_session_override: false,
        };
        let resolved = catalog::definition(state, &f, None)?;
        d.override_policy.remove("preset");
        d.override_policy.extend(resolved.override_policy);
    }
    Ok(d)
}

/// The same catalog and runtime admission used by interactive Agent creation.
pub async fn blueprint_admission(
    state: &AppState,
    owner: &str,
    definition: &AgentRevision,
) -> Result<String> {
    let provider = catalog::admit(&state.accounts, owner, definition)
        .await
        .map_err(anyhow::Error::msg)?;
    let manifest = catalog::manifest(state, &provider)?;
    Ok(crate::managed_calls::canonical_digest(&json!([
        manifest,
        state.service_config.current().to_json(),
        definition
    ])))
}
