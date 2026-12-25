//! Bounded adapters to the product's existing handlers and command dispatcher.
//! No URL, HTTP headers, cookie, host delegation or arbitrary command is accepted.
use super::*;
use crate::admin::AdminRole;
use crate::agent_api::control as catalog;
use crate::server as web;
use crate::store::agent_api_operations::Admission;
use axum::{
    Router,
    body::Body,
    http::{Method, Request},
    routing::{MethodRouter, delete, get, patch, post, put},
};
use serde::Deserialize;
use tower::ServiceExt as _;

mod account_routes;
mod agent_target;
mod apply;
mod browser_routes;
mod config_routes;
mod context_routes;
mod diagnostics_routes;
mod experiments_control;
mod p10_profiles;
mod sol_delegation;
mod spawn;
pub(super) use apply::apply;
#[cfg(test)]
use apply::{operation_digest, submission_reply};
mod delegate;
mod substate_routes;
mod validation;
use validation::{command_value, uri};

static EFFECTS: LazyLock<Arc<Semaphore>> = LazyLock::new(|| Arc::new(Semaphore::new(16)));

async fn identity(
    state: &AppState,
    parent: &SessionMeta,
    write: bool,
) -> Result<web::AuthenticatedProductRequest, &'static str> {
    if !parent_current(&state.hub, parent) {
        return Err("permission_denied");
    }
    let owner = parent.owner_user_id.as_deref().ok_or("permission_denied")?;
    let user = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .user_by_id(owner)
        .await
        .map_err(|_| "unavailable")?
        .ok_or("permission_denied")?;
    if user.disabled_at_ms.is_some() {
        return Err("permission_denied");
    }
    if !parent_current(&state.hub, parent) {
        return Err("permission_denied");
    }
    let auth = web::AuthenticatedProductRequest {
        principal: web::product_principal(&state.hub, &user),
        caller: crate::prompt_origin::RequestCaller::agent(&parent.id),
        cookie_session: None,
        device_identity: None,
        permissions: None,
    }
    .observe_permissions(&state.hub)
    .map_err(|()| "permission_denied")?;
    if write && !auth.principal.can_reorder() {
        return Err("permission_denied");
    }
    Ok(auth)
}

fn target(hub: &crate::core::Hub, parent: &SessionMeta, input: &Value) -> Result<(), ActionError> {
    if let Some(id) = input.get("session_id") {
        let id = id
            .as_str()
            .filter(|id| crate::managed_calls::valid_id(id))
            .ok_or_else(|| ActionError::argument("session_id must be an id string"))?;
        if hub.session_info(id).is_none_or(|info| {
            info.meta.system || info.meta.closing || info.meta.owner_user_id != parent.owner_user_id
        }) {
            return Err("not_found".into());
        }
    }
    Ok(())
}

fn parent_current(hub: &crate::core::Hub, parent: &SessionMeta) -> bool {
    hub.session_info(&parent.id).is_some_and(|info| {
        let current = &info.meta;
        !current.system
            && !current.closing
            && current.owner_user_id == parent.owner_user_id
            && current.provider == parent.provider
            && current.provider_version == parent.provider_version
            && current.provider_generation_digest == parent.provider_generation_digest
            && current.provider_auth_generation == parent.provider_auth_generation
            && current.cwd == parent.cwd
            && current.machine_id == parent.machine_id
            && current.execution_binding == parent.execution_binding
            && current.agent_session_id == parent.agent_session_id
    })
}

async fn current_identity(
    state: &AppState,
    parent: &SessionMeta,
    auth: &web::AuthenticatedProductRequest,
) -> Result<(), &'static str> {
    actions::read_parent(&state.hub, state.store.as_ref(), parent).await?;
    if !parent_current(&state.hub, parent)
        || !auth
            .permissions
            .as_ref()
            .is_some_and(|observation| observation.current(&state.hub, &auth.principal.username))
    {
        return Err("permission_denied");
    }
    Ok(())
}

fn route_permission(
    name: &str,
    principal: &crate::product_auth::ProductPrincipal,
    method: &Method,
    path: &str,
) -> Result<(), &'static str> {
    use web::RouteAuth;
    let allowed = match web::classify_route(method, path) {
        // Shared Tools defaults have an owner-only writer; reject before
        // dispatch like the Web handler does.
        _ if matches!(
            name,
            "tools.resources"
                | "tools.resource_revision"
                | "tools.defaults_set"
                | "tools.profile_narrow"
                | "tools.profile_adopt"
        ) =>
        {
            principal.role == AdminRole::Owner
        }
        RouteAuth::Public | RouteAuth::Product | RouteAuth::ProductSessionSee => true,
        RouteAuth::ProductOperator
        | RouteAuth::ProductOrAdminOperator
        | RouteAuth::ProductSessionMutate => principal.can_reorder(),
        _ => false,
    };
    if allowed {
        Ok(())
    } else {
        Err("permission_denied")
    }
}

fn permitted(name: &str, principal: &crate::product_auth::ProductPrincipal) -> bool {
    let Some(spec) = catalog::find(name) else {
        return false;
    };
    if spec.write && !principal.can_reorder() {
        return false;
    }
    if name == "configuration.service_set" || name.starts_with("admission.") {
        return principal.role == AdminRole::Owner;
    }
    route(name).is_none_or(|(method, pattern, _)| {
        let path = pattern
            .split('/')
            .map(|part| {
                if part.starts_with('{') {
                    "target"
                } else {
                    part
                }
            })
            .collect::<Vec<_>>()
            .join("/");
        route_permission(
            name,
            principal,
            &method.parse().expect("static method"),
            &path,
        )
        .is_ok()
    })
}

fn scoped_targets(
    hub: &crate::core::Hub,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
) -> Result<(), ActionError> {
    // Preserve the old input contract for matching operation receipt replay.
    // New operations definitively refuse without resolving the target.
    if name == "sessions.sol_delegation_set" {
        return sol_delegation::validate_input(input);
    }
    if name == "sessions.sol_delegation" {
        only_keys(input, &["session_id"]).map_err(ActionError::validation)?;
        if arg_str(input, "session_id").map_err(ActionError::validation)? != parent.id {
            return Err("not_owner".into());
        }
    }
    target(hub, parent, input)?;
    if let Some(id) = input.get("to_session") {
        target(hub, parent, &json!({"session_id":id}))?;
    }
    if let Some(ids) = input.get("session_ids") {
        for id in ids
            .as_array()
            .ok_or_else(|| ActionError::argument("session_ids must be an array of session IDs"))?
        {
            target(hub, parent, &json!({"session_id":id}))?;
        }
    }
    if name != "sync.apply" {
        return Ok(());
    }
    let state = input["state"]
        .as_str()
        .ok_or_else(|| ActionError::argument("state must be a supported sync scope string"))?;
    let args = &input["args"];
    if let Some(id) = web::session_id_from_sync_state(state) {
        return target(hub, parent, &json!({"session_id":id}));
    }
    match state {
        "title" => target(hub, parent, &json!({"session_id":args["session_id"]})),
        "order" | "folders" if state == "order" || input["name"] == "place" => {
            let field = if state == "order" {
                "order"
            } else {
                "session_ids"
            };
            for id in args[field].as_array().ok_or_else(|| {
                ActionError::argument(format!("{field} must be an array of session IDs"))
            })? {
                target(hub, parent, &json!({"session_id":id}))?;
            }
            Ok(())
        }
        "folders" | "workspace-order" => Ok(()), // scoped FolderActor in the existing writer
        _ => Err("invalid_argument".into()),
    }
}

fn execution_machine(meta: &SessionMeta) -> Option<String> {
    meta.execution_machine()
}

fn named_sessions<'a>(name: &str, input: &'a Value) -> Vec<&'a str> {
    let mut named: Vec<&str> = ["session_id", "to_session"]
        .iter()
        .filter_map(|key| input.get(key)?.as_str())
        .collect();
    let list = |value: &'a Value| {
        value
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
    };
    named.extend(list(&input["session_ids"]));
    if name == "sync.apply" {
        let args = &input["args"];
        named.extend(
            input["state"]
                .as_str()
                .and_then(web::session_id_from_sync_state),
        );
        named.extend(args["session_id"].as_str());
        named.extend(list(&args["order"]));
        named.extend(list(&args["session_ids"]));
    }
    named
}

fn placement_stays_on(body: &Value, own: &str, parent: &SessionMeta) -> bool {
    // An omitted runtime would resolve later from a folder or Service default,
    // so a remote parent must name one this check can see.
    body["machine_id"].as_str() == Some(own)
        && body["runtime_machine_id"]
            .as_str()
            .is_some_and(|runtime| runtime == own || runtime == parent.machine_id)
}

/// A parent executing outside the Controller's host holds no authority over
/// other Machines or the Service. An agent on OVH could otherwise steer a Hawk
/// session, which is a shell on the Controller host. Colocated parents are
/// already inside that boundary. Unlisted operations are refused, so a new
/// write stays closed until it is classified here.
fn machine_scope(
    hub: &crate::core::Hub,
    colocated: &std::collections::BTreeSet<String>,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
) -> Result<(), &'static str> {
    const DENIED: &str = "machine_scope_denied";
    if name == "sessions.sol_delegation_set" {
        // Its post-admission path only replays a receipt or refuses; it
        // cannot act on any Machine or session.
        return Ok(());
    }
    let own = execution_machine(parent).ok_or(DENIED)?;
    if colocated.contains(&own) {
        return Ok(());
    }
    let sessions = named_sessions(name, input);
    for id in &sessions {
        let target = hub.session_info(id).ok_or("not_found")?;
        if execution_machine(&target.meta).as_deref() != Some(own.as_str()) {
            return Err(DENIED);
        }
    }
    let allowed = match name {
        "sessions.create" => placement_stays_on(&input["body"], &own, parent),
        "sessions.context_set" => {
            !sessions.is_empty()
                && match input["body"].get("next_agent") {
                    None | Some(Value::Null) => true,
                    Some(next) => placement_stays_on(next, &own, parent),
                }
        }
        // The staged destination is created at send time, not when it was set.
        "sessions.context_send" => {
            !sessions.is_empty()
                && stored_next_agent(hub, sessions[0])?
                    .is_none_or(|next| placement_stays_on(&serde_json::json!(next), &own, parent))
        }
        // A folder holds sessions on any Machine.
        "sessions.trash" | "sessions.restore" | "sessions.purge" => {
            !sessions.is_empty()
                && input["folder_ids"]
                    .as_array()
                    .is_none_or(std::vec::Vec::is_empty)
        }
        "machines.refresh" | "machines.maintenance_set" | "projects.request" => {
            input["machine"].as_str() == Some(own.as_str())
        }
        // Requests observations from the shared collectors; changes no policy.
        "usage.refresh" => true,
        "sync.apply" => match input["state"].as_str() {
            Some("title" | "order") => true,
            Some("folders") => input["name"] == "place",
            Some("workspace-order") | None => false,
            Some(_) => !sessions.is_empty(),
        },
        // Judged by the operation's contract, never by what a caller adds.
        _ => {
            !sessions.is_empty()
                && catalog::find(name).is_some_and(|op| op.input.contains("session_id:string"))
        }
    };
    if allowed { Ok(()) } else { Err(DENIED) }
}

fn stored_next_agent(
    hub: &crate::core::Hub,
    id: &str,
) -> Result<Option<crate::session_context::NextAgent>, &'static str> {
    crate::session_context::read(hub, id)
        .map(|context| context.next_agent)
        .map_err(|_| "unavailable")
}

/// Same conversation family: walk continuation and fork links to their roots.
/// `None` when a link is missing or the walk is cut short: the true root is then
/// unknown, and callers must not read that as an unrelated session.
fn lineage_root(hub: &crate::core::Hub, session: &SessionMeta) -> Option<String> {
    let mut current = session.id.clone();
    let mut visited = std::collections::HashSet::with_capacity(8);
    visited.insert(current.clone());
    // Walk durable auth_parent edges with explicit root tracking: an unknown
    // purged pre-migration intermediate returns None so `same_lineage` fails
    // closed instead of mistaking a missing edge for a known root.
    for _ in 0..256 {
        match hub.auth_parent_status(&current) {
            crate::core::AuthParentStatus::KnownRoot => return Some(current),
            crate::core::AuthParentStatus::Unknown => return None,
            crate::core::AuthParentStatus::Parent {
                parent_id,
                parent_is_root,
            } => {
                if !visited.insert(parent_id.clone()) {
                    return None;
                }
                if parent_is_root {
                    return Some(parent_id);
                }
                current = parent_id;
            }
        }
    }
    None
}

fn same_lineage(hub: &crate::core::Hub, first: &SessionMeta, second: &SessionMeta) -> bool {
    first.id == second.id
        || match (lineage_root(hub, first), lineage_root(hub, second)) {
            (Some(first), Some(second)) => first == second,
            _ => true,
        }
}

/// Calls and memory are what a person approves for a session, so its own agent
/// cannot grant them to itself or to a session continuing its conversation.
fn tools_widening(
    hub: &crate::core::Hub,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
) -> Result<(), ActionError> {
    const DENIED: &str = "tools_widening_denied";
    match name {
        // Clearing shared defaults can restore what this session's policy denies.
        "tools.defaults_set" => Err(DENIED.into()),
        "configuration.service_set"
            if input["changes"].as_object().is_some_and(|changes| {
                changes
                    .keys()
                    .any(|key| key.starts_with("capabilities.") || key.starts_with("delegation."))
            }) =>
        {
            Err(DENIED.into())
        }
        "tools.session_set" => {
            let target = input["session_id"].as_str().ok_or("invalid_argument")?;
            let target = hub.session_info(target).ok_or("not_found")?.meta;
            // Every target: a copy or a created session shares no lineage, so
            // limiting this to the lineage would let either grant the other.
            let update =
                serde_json::from_value(input["body"].clone()).map_err(ActionError::from)?;
            if web::agent_tools::override_widens(hub, &target, &update) {
                return Err(DENIED.into());
            }
            Ok(())
        }
        // A fresh session must not shed the switches a person set on this one.
        "sessions.create" => {
            let provider = input["body"]["provider"]
                .as_str()
                .unwrap_or(&parent.provider);
            if web::agent_tools::fresh_session_widens(hub, parent, provider) {
                return Err(DENIED.into());
            }
            Ok(())
        }
        // A copy that drops the source's settings starts from the defaults.
        "sessions.duplicate" if input["body"]["inherit_settings"] == false => {
            let provider = input["body"]["provider"]
                .as_str()
                .unwrap_or(&parent.provider);
            if web::agent_tools::fresh_session_widens(hub, parent, provider) {
                return Err(DENIED.into());
            }
            Ok(())
        }
        "sessions.context_set" | "sessions.context_send" => {
            let source = input["session_id"].as_str().ok_or("invalid_argument")?;
            let source = hub.session_info(source).ok_or("not_found")?.meta;
            if !same_lineage(hub, parent, &source) {
                return Ok(());
            }
            // Only inheritance carries the source's Tools to the continuation.
            let sheds = if name == "sessions.context_set" {
                input["body"]["next_agent"]["inherit_settings"] == false
            } else {
                stored_next_agent(hub, &source.id)?.is_some_and(|next| !next.inherit_settings)
            };
            if sheds { Err(DENIED.into()) } else { Ok(()) }
        }
        _ => Ok(()),
    }
}

fn write_gate(
    state: &AppState,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
    is_delegation: bool,
) -> Result<(), ActionError> {
    match name {
        // The message behind the hold may have arrived: only a person decides.
        "accounts.browser_reset" | "queue.release_hold" => {
            return Err("owner_only_preference".into());
        }
        "accounts.control" => {
            let request: web::provider_accounts::controls::http::ControlRequest =
                serde_json::from_value(input["body"].clone()).map_err(ActionError::from)?;
            if request.requires_person() {
                return Err("owner_only_preference".into());
            }
        }
        "configuration.service_set" => config_routes::check_service_patch(input)?,
        _ => {}
    }
    machine_scope(&state.hub, &state.colocated_machines, parent, name, input)?;
    experiments_control::check_ai_write_policy(state, parent, name, input)?;
    // Capability overrides also need the live Service selectors; the
    // existing SessionTools policy only depends on the Hub settings.
    if name == "tools.capabilities_set" {
        let target = input["session_id"].as_str().ok_or("invalid_argument")?;
        let target = state.hub.session_info(target).ok_or("not_found")?.meta;
        let update = serde_json::from_value(input["body"].clone()).map_err(ActionError::from)?;
        return web::capability_exposure::ensure_narrowing(state, &target, update)
            .map_err(Into::into);
    }
    // Only the internal delegation path initializes the child with the
    // planner's effective Tools instead of the destination Provider defaults.
    if is_delegation && name == "sessions.create" {
        return Ok(());
    }
    tools_widening(&state.hub, parent, name, input)
}

/// [`write_gate`], then the Codex model policy for agent-chosen
/// configuration: sessions an agent creates, duplicates or hands context to
/// (including delegations), and configuration it writes. GPT 6.2 retirement
/// still applies during the temporary Astra effort exception.
async fn admit_write(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
    is_delegation: bool,
) -> Result<(), ActionError> {
    use web::codex_models as codex;
    write_gate(state, parent, name, input, is_delegation)?;
    let body = &input["body"];
    let (provider, preset, config) = match name {
        "sessions.create" | "sessions.duplicate" | "sessions.fork" => (
            body["provider"].clone(),
            body["preset"].clone(),
            body.get("config").cloned(),
        ),
        "sessions.context_set" => {
            let next = &body["next_agent"];
            (
                next["provider"].clone(),
                next["preset"].clone(),
                next.get("config").cloned(),
            )
        }
        // Only a model or reasoning write chooses a model or effort.
        "sessions.configure"
            if matches!(
                input["config_id"].as_str(),
                Some("model" | "reasoning_effort")
            ) =>
        {
            let Some(meta) = input["session_id"]
                .as_str()
                .and_then(|id| state.hub.session_info(id))
                .map(|info| info.meta)
            else {
                return Ok(());
            };
            let mut current = json!({});
            let options = state.hub.config_options(&meta.id);
            for option in options
                .as_ref()
                .and_then(Value::as_array)
                .into_iter()
                .flatten()
            {
                if let Some(id) = option["id"].as_str() {
                    current[id] = option["currentValue"].clone();
                }
            }
            if let Some(id) = input["config_id"].as_str() {
                current[id] = input["value"].clone();
            }
            (json!(meta.provider), Value::Null, Some(current))
        }
        _ => return Ok(()),
    };
    if provider.as_str() != Some("codex") {
        return Ok(());
    }
    let presets = web::agent_tools::presets_on(state, "codex", None);
    let preset = preset.as_str();
    let values = codex::effective_values(&presets, preset, config.as_ref());
    // Reconfiguring a running 6.2 session's effort keeps it on 6.2; choosing
    // a 6.2 model or preset for new work is refused.
    let retired = preset.is_some_and(codex::retired_preset_id)
        || values["model"].as_str().is_some_and(codex::retired_model);
    if retired && (name != "sessions.configure" || input["config_id"] == "model") {
        return Err(codex::RETIRED_CODE.into());
    }
    if !web::managed_calls::relaxed_first_party_provider("codex")
        && codex::restricted_values(&values)
        && !web::managed_calls::owner_approved_restricted_effort(state, &parent.id).await
    {
        return Err("astra_max_approval_required".into());
    }
    Ok(())
}

fn session_settings_route(
    name: &str,
) -> Option<(&'static str, &'static str, MethodRouter<Arc<AppState>>)> {
    Some(match name {
        "tools.resources" => (
            "GET",
            "/api/agent-resources",
            get(web::agents::resources::cards),
        ),
        "tools.resource_revision" => (
            "POST",
            "/api/agent-resources",
            post(web::agents::resources::append),
        ),
        "tools.profile_narrow" => (
            "POST",
            "/api/policy-profiles/{profile}/revisions",
            post(web::agents::policy::narrow),
        ),
        "tools.profile_adopt" => (
            "POST",
            "/api/agents/{agent}/resources",
            post(web::agents::policy::adopt),
        ),
        "tools.defaults" => ("GET", "/api/agent-tools", get(web::agent_tools::list)),
        "tools.session" => (
            "GET",
            "/api/sessions/{session_id}/tools",
            get(web::agent_tools::session),
        ),
        "tools.defaults_set" => (
            "PUT",
            "/api/agent-tools/{provider}",
            put(web::agent_tools::configure_agent),
        ),
        "tools.session_set" => (
            "PUT",
            "/api/sessions/{session_id}/tools",
            put(web::agent_tools::configure_session),
        ),
        "tools.capabilities" => (
            "GET",
            "/api/sessions/{session_id}/capabilities",
            get(web::capability_exposure::session),
        ),
        "tools.capabilities_set" => (
            "PUT",
            "/api/sessions/{session_id}/capabilities",
            put(web::capability_exposure::configure_session),
        ),
        "sessions.sol_delegation" => (
            "GET",
            "/api/sessions/{session_id}/sol-delegation",
            get(web::sol_delegation::session),
        ),
        "sessions.sol_delegation_set" => (
            "PUT",
            "/api/sessions/{session_id}/sol-delegation",
            put(web::sol_delegation::configure_session),
        ),
        _ => return None,
    })
}

fn route(name: &str) -> Option<(&'static str, &'static str, MethodRouter<Arc<AppState>>)> {
    Some(match name {
        "machines.refresh" => (
            "POST",
            "/api/machines/{machine}/refresh",
            post(web::api_machine_refresh),
        ),
        "sessions.placements" => (
            "GET",
            "/api/execution-environments",
            get(web::execution::sessions::availability),
        ),

        "sessions.calls" => (
            "GET",
            "/api/sessions/{session_id}/calls",
            get(web::managed_calls::list),
        ),
        "queue.delivery_receipt" => (
            "GET",
            "/api/sessions/{session_id}/delivery/{operation}",
            get(web::send_delivery::receipt),
        ),
        "sessions.call" => (
            "GET",
            "/api/sessions/{session_id}/calls/{call}",
            get(web::managed_calls::inspect),
        ),
        "sessions.call_cancel" => (
            "POST",
            "/api/sessions/{session_id}/calls/{call}/cancel",
            post(web::managed_calls::cancel),
        ),
        "sessions.calls_dismiss" => (
            "POST",
            "/api/sessions/{session_id}/calls/dismiss",
            post(web::managed_calls::dismiss),
        ),
        "plugins.history" => (
            "GET",
            "/api/machines/{machine}/plugins/{plugin}/lifecycle-history",
            get(web::plugin_history::get_history),
        ),
        "sessions.questions" => (
            "GET",
            "/api/sessions/{session_id}/question-pages",
            get(web::api_question_pages),
        ),
        "sessions.question" => (
            "GET",
            "/api/sessions/{session_id}/question-pages/{page}",
            get(web::api_question_page),
        ),
        "documents.undo_copy" => (
            "DELETE",
            "/api/sessions/{session_id}/draft-copies/{cmid}",
            delete(web::draft_documents::undo_copy),
        ),
        "queue.options" => (
            "GET",
            "/api/sessions/{session_id}/delivery-options",
            get(web::send_delivery::options),
        ),
        "sessions.config_revert" => (
            "GET",
            "/api/sessions/{session_id}/config-revert",
            get(web::config_revert::get),
        ),
        "sessions.config_revert_restore" => (
            "POST",
            "/api/sessions/{session_id}/config-revert/restore",
            post(web::config_revert::restore),
        ),
        "queue.policy_set" => (
            "PUT",
            "/api/sessions/{session_id}/delivery-policy",
            put(web::send_delivery::set_policy),
        ),
        "queue.release_hold" => (
            "POST",
            "/api/sessions/{session_id}/delivery-hold/release",
            post(web::send_delivery::release),
        ),
        "plugins.catalog" => ("GET", "/api/plugins", get(web::api_plugins)),
        "plugins.call" => (
            "POST",
            "/api/plugins/{plugin}/call",
            post(web::api_plugin_call),
        ),
        "plugins.installations" => (
            "GET",
            "/api/machines/{machine}/plugins",
            get(web::api_machine_plugins),
        ),

        "machines.health" => (
            "GET",
            "/api/machines/{machine}/deployment-health",
            get(web::api_machine_deployment_health),
        ),
        "machines.durable_state" => (
            "GET",
            "/api/machines/{machine}/durable-state",
            get(web::api_machine_durable_state),
        ),
        "machines.maintenance" => (
            "GET",
            "/api/session-maintenance",
            get(web::session_maintenance::inventory),
        ),
        "machines.maintenance_set" => (
            "PUT",
            "/api/machines/{machine}/maintenance",
            put(web::session_maintenance::configure),
        ),
        "projects.list" => (
            "GET",
            "/api/machines/{machine}/projects",
            get(web::projects::list),
        ),
        "projects.policies" => ("GET", "/api/project-policies", get(web::projects::policies)),
        "projects.placements" => (
            "GET",
            "/api/project-placements",
            get(web::projects::placements),
        ),
        "projects.request" => (
            "POST",
            "/api/machines/{machine}/projects",
            post(web::projects::request),
        ),
        "projects.policy_set" => (
            "PUT",
            "/api/machines/{machine}/project-policy",
            put(web::projects::update_policy),
        ),
        "folders.list" => ("GET", "/api/folders", get(web::folder_defaults::list)),
        "folders.defaults" => (
            "GET",
            "/api/folders/{folder}/defaults",
            get(web::folder_defaults::get_defaults),
        ),
        "folders.create" => ("POST", "/api/folders", post(web::folder_defaults::create)),
        "folders.defaults_set" => (
            "PATCH",
            "/api/folders/{folder}/defaults",
            patch(web::folder_defaults::update),
        ),
        "sessions.create" | "sessions.delegate" => (
            "POST",
            "/api/sessions",
            post(web::api_new_session_with_inheritance),
        ),
        "sessions.reload_plan" => (
            "GET",
            "/api/sessions/{session_id}/reload",
            get(web::api_session_reload_plan),
        ),
        "sessions.reload" => (
            "POST",
            "/api/sessions/{session_id}/reload",
            post(web::api_session_reload),
        ),
        "sessions.update_policy" => (
            "PUT",
            "/api/sessions/{session_id}/reload",
            put(web::session_provider_updates::configure),
        ),
        "sessions.hibernate" => (
            "POST",
            "/api/sessions/{session_id}/hibernate",
            post(web::api_session_hibernate),
        ),
        "sessions.cache_protection" => (
            "GET",
            "/api/sessions/{session_id}/cache-protection",
            get(web::api_session_cache_protection),
        ),
        "usage.executor_set" => (
            "PUT",
            "/api/usage/{account}/executor",
            put(web::api_usage_executor_update),
        ),
        "usage.reset" => (
            "POST",
            "/api/usage/{account}/reset",
            post(web::api_provider_reset),
        ),
        "usage.reset_schedule" => (
            "PUT",
            "/api/usage/{account}/reset/schedule",
            put(web::api_provider_reset_schedule),
        ),
        "usage.reset_cancel" => (
            "DELETE",
            "/api/usage/{account}/reset/schedule",
            delete(web::api_provider_reset_cancel),
        ),
        "usage.activity" => (
            "GET",
            "/api/usage/{account}/activity",
            get(web::api_usage_activity),
        ),
        "usage.logs" => ("GET", "/api/usage/logs", get(web::api_usage_logs)),
        "documents.history" => (
            "GET",
            "/api/drafts/{id}/history/index",
            get(web::draft_documents::history_index),
        ),
        "documents.history_snapshot" => (
            "GET",
            "/api/drafts/{id}/history/{revision}",
            get(web::draft_documents::history_snapshot),
        ),
        _ => {
            return diagnostics_routes::diagnostics_route(name)
                .or_else(|| session_settings_route(name))
                .or_else(|| context_routes::context_route(name));
        }
    })
}

fn command(name: &str) -> Option<(&'static str, &'static str)> {
    Some(match name {
        "sessions.wake" => ("open_session", "session_id"),
        "sessions.rename" => ("rename_session", "session_id title"),
        "sessions.pause" => ("set_paused", "session_id paused"),
        "sessions.configure" => ("set_config_option", "session_id config_id value"),
        "sessions.cancel" => ("cancel", "session_id"),
        "sessions.cancel_subagent" => ("cancel_subagent", "session_id subagent_session_id"),
        "sessions.retry" => ("retry_turn", "session_id"),
        "sessions.reset" => ("reset_session", "session_id"),
        "sessions.delete" => ("delete_session", "session_id"),
        "sessions.trash" => ("trash_items", "session_ids folder_ids"),
        "sessions.restore" => ("restore_items", "session_ids folder_ids"),
        "sessions.purge" => ("purge_items", "session_ids folder_ids"),
        "queue.submit" => ("submit", "session_id text content front force delivery"),
        "queue.edit" => ("edit_queued", "session_id id text content"),
        "queue.remove" => ("remove_queued", "session_id id"),
        "queue.clear" => ("clear_queue", "session_id"),
        "queue.send" => ("request_send_queued", "session_id id"),
        "queue.force_send" => ("force_push_queued", "session_id id"),
        "queue.to_draft" => ("queued_to_draft", "session_id id"),
        "queue.reorder" => ("reorder_queue", "session_id order"),
        "drafts.add" => ("add_draft", "session_id text content"),
        "drafts.edit" => ("edit_draft", "session_id id text content"),
        "drafts.remove" => ("remove_draft", "session_id id"),
        "drafts.move" => ("move_draft", "session_id id to_session"),
        "drafts.clear" => ("clear_drafts", "session_id"),
        "drafts.activate" => ("activate_draft", "session_id id"),
        "drafts.activate_all" => ("activate_all_drafts", "session_id"),
        "drafts.reorder" => ("reorder_drafts", "session_id order"),
        "drafts.schedule" => (
            "schedule_draft",
            "session_id id text content fire_at_ms delivery",
        ),
        "drafts.unschedule" => ("unschedule_draft", "session_id id"),
        "sessions.review_open" => ("sync", "session_id path line"),
        "sync.apply" => ("sync", "state name args"),
        _ => return None,
    })
}

/// A product command through the Web command path, which reports only
/// accepted/rejected. A managed child's configuration belongs to its call:
/// that definite refusal is a rejected receipt with its reason, never an
/// unknown outcome.
async fn run_command(
    state: &Arc<AppState>,
    auth: &web::AuthenticatedProductRequest,
    name: &str,
    input: &Value,
    operation: &str,
) -> Result<Value, String> {
    if (name == "sessions.configure" || name == "queue.submit")
        && input["session_id"]
            .as_str()
            .is_some_and(|id| state.hub.is_managed_child(id) || state.hub.is_orchestrated_child(id))
    {
        return Ok(json!({"status":"rejected","error":"subagent_or_managed_child_protected"}));
    }
    let value = command_value(name, input, operation)?;
    if web::settled_pause::refuses_value(state, &auth.caller, &value) {
        return Ok(json!({"status":"rejected","error":crate::core::PAUSE_NEEDS_A_PERSON}));
    }
    let mut principal = auth.principal.clone();
    principal.role = AdminRole::Operator;
    let accepted = web::handle_command(
        state,
        &principal,
        &auth.caller,
        &value.to_string(),
        &mut HashMap::new(),
        None,
    )
    .await;
    Ok(
        json!({"status":if accepted {"accepted"} else {"rejected"},"completion":"observe domain state"}),
    )
}

async fn dispatch_plugin_lifecycle(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    input: &Value,
    operation: Option<&str>,
    auth: &web::AuthenticatedProductRequest,
) -> Result<Value, String> {
    only_keys(input, &["machine", "plugin", "version", "digest", "body"])?;
    let machine = arg_str(input, "machine")?.to_owned();
    let plugin = arg_str(input, "plugin")?.to_owned();
    if web::service_managed_refusal(&state.plugins, &machine).is_some() {
        return Err("service_managed_membership".into());
    }
    let approval = web::operator_approval::OperatorApproval::capture_agent(
        state.as_ref().into(),
        &state.service_id,
        parent,
        auth,
    )
    .map_err(|_| "permission_denied")?;
    let response = match name {
        "plugins.install" => {
            only_keys(input, &["machine", "plugin", "version", "digest"])?;
            let request = web::PluginInstallRequest {
                operation_id: operation.ok_or("invalid_operation")?.to_owned(),
                version: arg_str(input, "version")?.to_owned(),
                digest: input["digest"]
                    .as_str()
                    .filter(|digest| {
                        digest.strip_prefix("sha256:").is_some_and(|hash| {
                            hash.len() == 64 && hash.bytes().all(|b| b.is_ascii_hexdigit())
                        })
                    })
                    .ok_or("invalid_argument")?
                    .to_owned(),
            };
            web::plugin_install::confirmed_install(
                Arc::clone(&state.plugins),
                machine,
                plugin,
                request,
                approval,
            )
            .await
        }
        "plugins.uninstall_plan" => {
            only_keys(input, &["machine", "plugin"])?;
            web::preview_machine_plugin_uninstall(
                Arc::clone(&state.plugins),
                machine,
                plugin,
                approval.actor().clone(),
            )
            .await
        }
        _ => {
            only_keys(input, &["machine", "plugin", "body"])?;
            let request =
                serde_json::from_value(input["body"].clone()).map_err(ActionError::from)?;
            web::plugin_uninstall::confirmed_uninstall(
                Arc::clone(&state.plugins),
                machine,
                plugin,
                request,
                approval,
            )
            .await
        }
    };
    response_value(response, true).await
}

async fn dispatch(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    name: &str,
    mut input: Value,
    (operation, wait, delegation): (Option<&str>, &mut web::peer_notices::Wait, Option<Value>),
    auth: &web::AuthenticatedProductRequest,
) -> Result<Value, String> {
    let spec = catalog::find(name).ok_or("unknown_operation")?;
    current_identity(state, parent, auth).await?;
    if spec.write && !auth.principal.can_reorder() {
        return Err("permission_denied".into());
    }
    scoped_targets(&state.hub, parent, name, &input)?;
    if spec.write {
        admit_write(state, parent, name, &input, delegation.is_some()).await?;
    }
    if name == "sessions.sol_delegation_set" {
        return Ok(sol_delegation::retired());
    }
    if input.get("to_session").is_some() {
        target(
            &state.hub,
            parent,
            &json!({"session_id":input["to_session"]}),
        )?;
    }
    if name == "operations.receipt" {
        only_keys(&input, &["operation"])?;
        return Ok(receipt_full(state, parent, arg_str(&input, "operation")?).await?);
    }
    if name == "sync.read" {
        only_keys(&input, &["state"])?;
        let scope = input["state"]
            .as_str()
            .filter(|s| s.len() <= 256)
            .ok_or("invalid_argument")?;
        if let Some(id) = web::session_id_from_sync_state(scope) {
            target(&state.hub, parent, &json!({"session_id":id}))?;
        } else if !matches!(scope, "title" | "order" | "workspace-order" | "folders") {
            return Err("invalid_argument".into());
        }
        let mut principal = auth.principal.clone();
        // Even an owner uses the Agent API's own-session visibility boundary.
        principal.role = crate::admin::AdminRole::Operator;
        let visible = state
            .hub
            .session_list()
            .iter()
            .filter(|s| !s.system && !s.closing && s.owner_user_id == parent.owner_user_id)
            .map(|s| s.id.clone())
            .collect();
        let frame = web::project_outbound(
            &state.hub,
            &principal,
            &visible,
            crate::core::Outbound::SyncPatch {
                state: scope.to_owned(),
                version: 0,
                value: state.hub.sync_value(scope),
                confirmed: vec![],
                resync: true,
            },
        )
        .ok_or("not_found")?;
        return Ok(serde_json::to_value(frame).map_err(|_| "unavailable")?["value"].clone());
    }
    if name.starts_with("configuration.") {
        return config_routes::dispatch_configuration(state, parent, name, &input, auth).await;
    }
    if name.starts_with("experiments.") {
        return experiments_control::dispatch(state, parent, name, input, operation, auth).await;
    }
    if name.starts_with("admission.") {
        return p10_profiles::dispatch(state, parent, name, input, operation, auth).await;
    }
    if matches!(
        name,
        "plugins.install" | "plugins.uninstall_plan" | "plugins.uninstall"
    ) {
        return dispatch_plugin_lifecycle(state, parent, name, &input, operation, auth).await;
    }
    if name == "queue.submit" && input["delivery"] == "session_default" {
        let session = arg_str(&input, "session_id")?;
        let Some(info) = state.hub.session_info(session) else {
            return Err("session_not_found".into());
        };
        input["delivery"] = if crate::wrap_up::is_antigravity_provider(&info.meta.provider) {
            json!("next_turn")
        } else {
            json!(match web::send_delivery::policy(&state.hub, session).mode {
                crate::send_delivery::DeliveryMode::Steer => "current_turn",
                crate::send_delivery::DeliveryMode::ToolBoundary => "next_checkpoint",
                crate::send_delivery::DeliveryMode::NextTurn => "next_turn",
            })
        };
    }
    let notify = web::peer_notices::admit(&state.hub, name, &mut input, &parent.id);
    let Ok(notify) = notify else {
        return Ok(notify.err().unwrap_or_default());
    };
    if matches!(name, "sessions.trash" | "sessions.purge")
        && input["session_ids"]
            .as_array()
            .is_some_and(|ids| ids.iter().any(|id| id == parent.id.as_str()))
    {
        return Err("would_interrupt_caller".into());
    }
    if input["session_id"] == parent.id
        && ((name == "queue.submit"
            && (input["force"] == true
                || matches!(
                    input["delivery"].as_str(),
                    Some("interrupt" | "current_turn" | "next_checkpoint" | "wrap_up")
                )))
            || matches!(
                name,
                "sessions.delete"
                    | "sessions.reset"
                    | "sessions.cancel"
                    | "sessions.reload"
                    | "sessions.hibernate"
                    | "sessions.retry"
                    | "queue.force_send"
            ))
    {
        return Err("would_interrupt_caller".into());
    }
    if name == "queue.submit"
        && matches!(
            input["delivery"].as_str(),
            Some("current_turn" | "next_checkpoint" | "interrupt")
        )
    {
        only_keys(
            &input,
            &[
                "session_id",
                "text",
                "content",
                "front",
                "force",
                "delivery",
                "target",
            ],
        )?;
        let session = arg_str(&input, "session_id")?;
        let mut body = input.clone();
        body.as_object_mut()
            .ok_or("invalid_argument")?
            .remove("session_id");
        let mut request: web::SessionPromptRequest =
            serde_json::from_value(body).map_err(ActionError::from)?;
        crate::send_delivery::SendDelivery::resolve(
            request.delivery,
            request.force,
            request.front,
        )?;
        if request.delivery == Some(crate::send_delivery::SendDelivery::Interrupt) {
            if request.target.is_none() {
                return Err("interrupt_requires_target_from_queue_options".into());
            }
            request.operation = Some(operation.ok_or("invalid_operation")?.to_owned());
            let (state, caller) = (Arc::clone(state), auth.caller.clone());
            let sent = web::send_delivery::submit(state, session.to_owned(), caller, request);
            return response_value(sent.await, true).await;
        }
        let operation = operation.ok_or("invalid_operation")?;
        let (text, content) = (&request.text, &request.content);
        web::send_delivery::take_message(state, session, operation, None, text, content).await?;
        let next = request.delivery == Some(crate::send_delivery::SendDelivery::NextCheckpoint);
        let effect = web::send_delivery::begin_recorded(
            state,
            session,
            &auth.caller,
            text,
            content,
            operation.to_owned(),
            request.target.as_ref(),
            next,
        )
        .await?;
        let mut receipt = web::send_delivery::result(&effect.outcome().await);
        receipt["delivery"] = json!(request.delivery);
        receipt["caller"] = json!(&auth.caller);
        receipt["origin"] = json!(crate::prompt_origin::DeliveryOrigin::from_caller(
            &auth.caller
        ));
        return Ok(receipt);
    }
    if name == "usage.refresh" {
        only_keys(&input, &["account"])?;
        let account = input
            .get("account")
            .map(|_| arg_str(&input, "account"))
            .transpose()?;
        if let Some(account) = account
            && let Ok(id) = account.parse::<crate::provider_account::ProviderAccountId>()
            && !id.is_default()
        {
            let owner = super::actions::account_owner(state, parent).await?;
            super::super::provider_accounts::usage::refresh_one(&state.accounts, &owner, &id)
                .await
                .map_err(str::to_owned)?;
            return super::super::provider_accounts::usage::read_one(&state.accounts, &owner, &id)
                .await
                .map_err(str::to_owned);
        }
        // A global refresh covers the caller's named accounts too, through
        // the same coalesced serial refresh as the Web's "refresh all".
        if account.is_none()
            && let Ok(owner) = super::actions::account_owner(state, parent).await
        {
            super::super::provider_accounts::usage::refresh_owner_accounts(&state.accounts, &owner);
        }
        let snapshot = state
            .usage
            .request_refresh(account)
            .await
            .map_err(|_| "invalid_argument")?;
        return Ok(json!({"status":"accepted","refreshing":snapshot.refreshing}));
    }
    if command(name).is_some() {
        let op = operation.ok_or("read_only")?;
        let receipt = run_command(state, auth, name, &input, op).await?;
        let call = (parent.id.as_str(), name, &input);
        return Ok(web::peer_notices::after_command(state, notify, call, op, receipt, wait).await);
    }
    let spawn = spawn::Spawn::prepare_for(name, &mut input)?;
    if name == "projects.placements" {
        only_keys(&input, &["machine"])?;
        input = json!({"query":{"machine_id":arg_str(&input,"machine")?}});
    }
    let (method, pattern, router) =
        substate_routes::resolve_router(state, name).ok_or("unknown_operation")?;
    if !spec.write && input.get("body").is_some() {
        return Err("invalid_argument".into());
    }
    let path = uri(pattern, &input)?;
    route_permission(
        name,
        &auth.principal,
        &method.parse().map_err(|_| "unavailable")?,
        path.split('?').next().unwrap_or(&path),
    )?;
    let request = delegate::delegated_product_request(
        method,
        &path,
        name,
        &input,
        auth,
        delegation.as_ref().map(|setting| (parent, setting)),
    )?;
    let response = router.oneshot(request).await.map_err(|_| "unavailable")?;
    let mut result = response_value(response, spec.write).await?;
    if let Some(spawn) = spawn {
        let actor = web::folder_actor(state, &auth.principal);
        spawn
            .finish(state, &parent.id, &actor, &mut result, delegation)
            .await;
        return Ok(web::peer_notices::after_create(state, notify, &parent.id, result, wait).await);
    }
    Ok(result)
}

fn product_request(
    method: &str,
    path: &str,
    name: &str,
    input: &Value,
    auth: &web::AuthenticatedProductRequest,
    delegation_source: Option<&SessionMeta>,
) -> Result<Request<Body>, &'static str> {
    let mut scoped = auth.clone();
    if name.starts_with("folders.") {
        scoped.principal.role = AdminRole::Operator;
    }
    let mut request = Request::builder()
        .method(method)
        .uri(path)
        .header("content-type", "application/json")
        .extension(scoped);
    if matches!(
        name,
        "diagnostics.observability_overview" | "diagnostics.ui_anomalies"
    ) {
        request = request.header("x-matrix-signal-domains", "extended");
    }
    if let Some(parent) = delegation_source {
        request = request.extension(web::SessionCreationInheritance {
            source_session_id: parent.id.clone(),
            delegated: true,
        });
    }
    let body = input.get("body").cloned().unwrap_or(json!({}));
    request
        .body(Body::from(body.to_string()))
        .map_err(|_| "invalid_argument")
}

async fn response_value(response: axum::response::Response, write: bool) -> Result<Value, String> {
    let status = response.status();
    // Internal handler output is never returned wholesale to the model. Allow
    // large documents/catalogs to be selected, while bounding local allocation.
    let bytes = axum::body::to_bytes(response.into_body(), 16 * 1024 * 1024)
        .await
        .map_err(|_| "selection_too_large")?;
    let value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes).unwrap_or_else(|_| json!(String::from_utf8_lossy(&bytes)))
    };
    if write {
        let receipt = account_routes::receipt_status(status, &value);
        Ok(json!({"status":receipt,"http_status":status.as_u16(),"result":value}))
    } else if status.is_success() {
        Ok(value)
    } else {
        // The handler's rejection (for example an unknown query field) is the
        // only actionable part; the broker splits it into a bounded message.
        let detail = match &value {
            Value::String(text) => text.clone(),
            Value::Null => String::new(),
            other => other.get("error").map_or_else(
                || other.to_string(),
                |error| {
                    error
                        .as_str()
                        .map_or_else(|| error.to_string(), str::to_owned)
                },
            ),
        };
        let detail: String = detail.chars().take(300).collect();
        Err(if detail.trim().is_empty() {
            format!("http_{}", status.as_u16())
        } else {
            format!("http_{}: {}", status.as_u16(), detail.trim())
        })
    }
}

pub(super) async fn read(
    state: &Arc<AppState>,
    parent: &SessionMeta,
    op: &str,
    args: Value,
) -> Result<Value, String> {
    match op {
        "control.list" => {
            only_keys(&args, &["domain"])?;
            let mut value = catalog::list(
                args.get("domain")
                    .map(|_| arg_str(&args, "domain"))
                    .transpose()?,
            );
            let auth = identity(state, parent, false).await.ok();
            let writes = control_supported(state, parent)
                && auth
                    .as_ref()
                    .is_some_and(|auth| auth.principal.can_reorder());
            value["writes_available"] = json!(writes);
            if let Some(operations) = value.get_mut("operations").and_then(Value::as_array_mut) {
                for op in operations {
                    op["available"] = json!(
                        auth.as_ref().is_some_and(|auth| permitted(
                            op["name"].as_str().unwrap(),
                            &auth.principal
                        )) && (op["write"] != true || writes)
                    );
                }
            }
            Ok(value)
        }
        "control.describe" => {
            only_keys(&args, &["name"])?;
            let name = arg_str(&args, "name")?;
            let mut value = catalog::describe(name).ok_or("unknown_operation")?;
            let auth = identity(state, parent, false).await.ok();
            value["available"] = json!(
                auth.as_ref()
                    .is_some_and(|auth| permitted(name, &auth.principal))
                    && (value["write"] != true || control_supported(state, parent))
            );
            Ok(value)
        }
        "control.read" => {
            only_keys(&args, &["name", "input", "selection"])?;
            let name = arg_str(&args, "name")?;
            if catalog::find(name).ok_or("unknown_operation")?.write {
                return Err("read_only".into());
            }
            let auth = identity(state, parent, false).await?;
            if permitted(name, &auth.principal) {
                query::analytical(&parent.id, name)?;
            }
            let value = dispatch(
                state,
                parent,
                name,
                args.get("input").cloned().unwrap_or(json!({})),
                (None, &mut Default::default(), None),
                &auth,
            )
            .await?;
            current_identity(state, parent, &auth).await?;
            scoped_targets(&state.hub, parent, name, &args["input"])?;
            Ok(
                json!({"revision":crate::managed_calls::canonical_digest(&value),"page":json_reads::select(&value,args.get("selection").unwrap_or(&json!({"describe":true})))?}),
            )
        }
        _ => Err("unknown_operation".into()),
    }
}

pub(super) async fn receipt(
    state: &AppState,
    parent: &SessionMeta,
    operation: &str,
) -> Result<Value, &'static str> {
    Ok(receipt_view(receipt_full(state, parent, operation).await?))
}

fn receipt_view(mut value: Value) -> Value {
    errors::complete_control_receipt(&mut value);
    if value["notify"] == "delivered_inline"
        || serde_json::to_vec(&value).is_ok_and(|bytes| bytes.len() <= 8 * 1024)
    {
        return value;
    }
    json!({"status":value["status"],"http_status":value["http_status"],"domain_operation":value["domain_operation"],"partial":true,
        "detail":"matrix.control.read('operations.receipt',{operation},selection)"})
}

async fn receipt_full(
    state: &AppState,
    parent: &SessionMeta,
    operation: &str,
) -> Result<Value, &'static str> {
    let auth = identity(state, parent, false).await?;
    let result = state
        .store
        .as_ref()
        .ok_or("unavailable")?
        .agent_operation_receipt(&auth.principal.user_id, &parent.id, operation)
        .await
        .map_err(|_| "unavailable")?;
    current_identity(state, parent, &auth).await?;
    Ok(match result {
        None => json!({"status":"unknown"}),
        Some(None) => json!({"status":"pending","outcome":"unknown"}),
        Some(Some(value)) => {
            web::peer_notices::replayed(state.store.as_ref(), &parent.id, Some(value), operation)
                .await?
        }
    })
}

#[cfg(test)]
#[path = "control_tests.rs"]
mod contract_tests;

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn sol_delegation_retired_agent_operations_replay_and_never_write() {
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("caller", "claude-code", false).await;
        fixture.add("other", "claude-code", false).await;
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
        );
        state
            .hub
            .set_config_preference(&parent.id, "model".into(), json!("opus"))
            .unwrap();
        let marker_key = cowboy::sol_delegation_delivery::setting_key(&parent.id);
        let marker = json!({"schema":1,"revision":3,"enabled":true});
        state
            .store
            .as_ref()
            .unwrap()
            .put_setting(&marker_key, &marker)
            .await
            .unwrap();
        state
            .hub
            .load_settings(vec![(marker_key.clone(), marker.clone())]);
        let worker = serde_json::from_value(json!({
            "session_id":parent.id, "worker_epoch":"worker-one", "generation":"worker-build",
            "state":"running", "config_options":[{"id":"model","currentValue":"opus"}],
            "launch":{
                "session_id":parent.id, "provider":parent.provider,
                "provider_version":parent.provider_version,
                "provider_generation_digest":parent.provider_generation_digest,
                "provider_behavior":parent.provider_behavior, "cwd":parent.cwd,
                "generation":"worker-build",
            }
        }))
        .unwrap();
        let runtime =
            crate::remote_runtime::RemoteRuntime::for_test(state.hub.clone(), vec![worker]);
        runtime.connect_for_test();
        runtime
            .managed_call_authority(&state.service_id, &parent)
            .unwrap();
        state
            .runtime_router
            .install(parent.machine_id.clone(), runtime);
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        let _connection = state.machine_control.install(
            parent.machine_id.clone(),
            "connection".into(),
            true,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );
        assert!(control_supported(state, &parent));
        let name = "sessions.sol_delegation_set";
        let own = "sessions.sol_delegation";
        assert_eq!(
            scoped_targets(&state.hub, &parent, own, &json!({"session_id":"other"}))
                .map_err(|error| error.code),
            Err("not_owner")
        );
        assert_eq!(
            scoped_targets(&state.hub, &parent, own, &json!({"session_id":parent.id}))
                .map_err(|error| error.code),
            Ok(())
        );
        let store = state.store.as_ref().unwrap();
        let legacy_request = json!({"name":name,"input":{"session_id":parent.id,"body":{"revision":1,"enabled":false}}});
        let old_receipt = json!({
            "status":"committed",
            "result":{"revision":2,"enabled":false,"effective":false,"eligible":true,
                "gate":{"available":null,"reason":"unknown","active":0,"max":3}},
            "domain_operation":"legacy-domain-op",
        });
        assert_eq!(
            store
                .admit_agent_operation(
                    OWNER_ID,
                    &parent.id,
                    "legacy",
                    &operation_digest(legacy_request.clone())
                )
                .await
                .unwrap(),
            Admission::New
        );
        store
            .finish_agent_operation(OWNER_ID, &parent.id, "legacy", &old_receipt)
            .await
            .unwrap();
        assert_eq!(
            apply(state, &parent, legacy_request.clone(), "legacy", (0, false))
                .await
                .unwrap(),
            old_receipt
        );
        let mut altered = legacy_request;
        altered["input"]["body"]["enabled"] = json!(true);
        assert_eq!(
            apply(state, &parent, altered, "legacy", (0, false))
                .await
                .map_err(|error| error.code),
            Err("operation_conflict")
        );

        for (operation, id, enabled) in [
            ("widen", parent.id.as_str(), true),
            ("narrow", parent.id.as_str(), false),
            ("cross-session", "other", false),
            ("absent-target", "missing", false),
        ] {
            let request = json!({"name":name,"input":{"session_id":id,"body":{"revision":3,"enabled":enabled}}});
            let reply = apply(state, &parent, request.clone(), operation, (0, false))
                .await
                .unwrap();
            let durable = tokio::time::timeout(Duration::from_secs(15), async {
                loop {
                    if let Some(Some(value)) = store
                        .agent_operation_receipt(OWNER_ID, &parent.id, operation)
                        .await
                        .unwrap()
                    {
                        break value;
                    }
                    tokio::time::sleep(Duration::from_millis(10)).await;
                }
            })
            .await
            .unwrap();
            assert_eq!(durable["status"], "rejected");
            assert_eq!(durable["error"], "operation_retired");
            assert!(
                durable["reason"]
                    .as_str()
                    .is_some_and(|reason| !reason.is_empty())
            );
            assert!(durable.get("http_status").is_none());
            assert!(reply == durable || reply["status"] == "pending");
            assert_eq!(
                apply(state, &parent, request, operation, (0, false))
                    .await
                    .unwrap(),
                durable
            );
        }
        assert_eq!(state.hub.setting(&marker_key), Some(marker.clone()));
        assert_eq!(store.get_setting(&marker_key).await.unwrap(), Some(marker));
        assert!(web::sol_delegation::has_legacy_context(
            &state.hub, &parent.id
        ));
        assert!(web::sol_delegation::setting(&state.hub, "other").is_none());
        for key in [
            "delegation.codex_min_remaining_percent",
            "delegation.sol_max_active_per_parent",
        ] {
            for value in [json!(1), Value::Null] {
                assert_eq!(
                    write_gate(
                        state,
                        &parent,
                        "configuration.service_set",
                        &json!({"changes":{(key):value}}),
                        false
                    )
                    .map_err(|error| error.code),
                    Err("tools_widening_denied"),
                );
            }
        }
    }

    #[tokio::test]
    async fn capability_exposure_owner_writes_use_cas_and_agents_can_only_narrow_any_target() {
        use crate::prompt_origin::RequestCaller;
        use axum::http::StatusCode;
        use web::capability_exposure::test_support::{Fixture, OWNER_ID};
        let fixture = Fixture::new(Arc::new(super::super::Bridge)).await;
        let state = &fixture.state;
        let parent = fixture.add("caller", "codex", false).await;
        let target = fixture.add("unrelated", "antigravity", true).await;
        // Exercise explicit owner opt-in and null-restoration independently
        // of the native-first defaults.
        let config = crate::config::check_text(
            crate::config::Scope::Service,
            r#"
            schema = 1
            [capabilities]
            commands = []
            code_reads = ["antigravity:remote"]
            post_edit_observe = ["antigravity:remote"]
            "#,
            None,
        );
        state.service_config.reload(&config).unwrap();
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"operator","grants":[{"account":"owner","role":"owner"}]}),
        );
        let owner = web::AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: AdminRole::Owner,
            },
            caller: RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        }
        .observe_permissions(&state.hub)
        .unwrap();
        let mut agent = owner.clone();
        agent.caller = RequestCaller::agent(&parent.id);
        let send = |auth: web::AuthenticatedProductRequest, name: &str, id: &str, body: Value| {
            let (method, pattern, router) = route(name).unwrap();
            let app = Router::new()
                .route(pattern, router)
                .with_state(state.clone());
            let request = Request::builder()
                .method(method)
                .uri(format!("/api/sessions/{id}/capabilities"))
                .header("content-type", "application/json")
                .extension(auth)
                .body(Body::from(body.to_string()))
                .unwrap();
            async move {
                let response = app.oneshot(request).await.unwrap();
                let status = response.status();
                let bytes = axum::body::to_bytes(response.into_body(), 4096)
                    .await
                    .unwrap();
                let body = serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null);
                (status, body)
            }
        };
        let read = "tools.capabilities";
        let write = "tools.capabilities_set";
        assert!(catalog::find(read).is_some_and(|op| !op.write));
        assert!(catalog::find(write).is_some_and(|op| op.write));
        let (status, initial) = send(owner.clone(), read, &target.id, Value::Null).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(initial["run_mode"], "remote");
        assert_eq!(initial["revision"], 0);
        assert!(initial["override"].is_null());
        assert_eq!(initial["effective"]["commands"], false);
        assert_eq!(initial["defaults"]["post_edit"], "shadow");
        let (_, native) = send(owner.clone(), read, &parent.id, Value::Null).await;
        assert_eq!(native["defaults"]["post_edit"], "off");
        assert_eq!(native["defaults"]["code_reads"], false);
        assert_eq!(native["effective"]["commands"], false);

        // Both own and unrelated targets reject a wider policy through
        // the normal Agent API write gate.
        for id in [&parent.id, &target.id] {
            let input = json!({"session_id":id,"body":{"revision":0,"values":{"commands":true}}});
            assert_eq!(
                write_gate(state, &parent, write, &input, false).map_err(|error| error.code),
                Err("tools_widening_denied")
            );
        }
        // The owner can widen code policy, but even an owner cannot
        // explicitly enable background commands on a native session.
        let (status, denied) = send(
            owner.clone(),
            write,
            &parent.id,
            json!({"revision":0,"values":{"commands":true}}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(denied["error"]["code"], "capability_disabled");
        let (status, denied) = send(
            agent.clone(),
            write,
            &parent.id,
            json!({"revision":0,"values":{"commands":true}}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(denied["error"]["code"], "tools_widening_denied");
        let (status, selected) = send(
            owner.clone(),
            write,
            &parent.id,
            json!({"revision":0,"values":{"code_reads":true,"post_edit":"shadow"}}),
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(selected["effective"]["code_reads"], true);
        assert_eq!(selected["effective"]["post_edit"], "shadow");
        assert_eq!(
            write_gate(
                state,
                &parent,
                "configuration.service_set",
                &json!({
                    "changes":{"capabilities.commands":["*:*"]},
                }),
                false,
            )
            .map_err(|error| error.code),
            Err("tools_widening_denied")
        );
        let wide = json!({"revision":0,"values":{"commands":true,"post_edit":"inject","code_reads":false}});
        let (status, denied) = send(agent.clone(), write, &target.id, wide.clone()).await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(denied["error"]["code"], "tools_widening_denied");

        // The owner's HTTP route is allowed to widen, and the complete
        // document becomes durable before the response is returned.
        let (status, updated) = send(owner.clone(), write, &target.id, wide).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(updated["revision"], 1);
        assert_eq!(updated["effective"]["commands"], true);
        assert_eq!(updated["effective"]["post_edit"], "inject");
        assert_eq!(updated["effective"]["code_reads"], false);
        let key = format!(
            "{}{}",
            crate::core::settings_keys::SESSION_CAPABILITIES_PREFIX,
            target.id
        );
        let store = state.store.as_ref().unwrap();
        assert_eq!(
            store.get_setting(&key).await.unwrap(),
            Some(updated["override"].clone())
        );

        let null_widens = json!({"revision":1,"values":{"code_reads":null}});
        assert_eq!(
            write_gate(
                state,
                &parent,
                write,
                &json!({"session_id":target.id,"body":null_widens}),
                false,
            )
            .map_err(|error| error.code),
            Err("tools_widening_denied")
        );
        let narrow = json!({"revision":1,"values":{"commands":null,"post_edit":"off"}});
        assert_eq!(
            write_gate(
                state,
                &parent,
                write,
                &json!({"session_id":target.id,"body":narrow}),
                false,
            )
            .map_err(|error| error.code),
            Ok(())
        );
        let (status, narrowed) = send(agent.clone(), write, &target.id, narrow).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(narrowed["revision"], 2);
        assert_eq!(
            narrowed["override"],
            json!({"schema":1,"revision":2,"post_edit":"off","code_reads":false})
        );
        assert_eq!(narrowed["effective"]["commands"], false);
        let (status, denied) = send(
            agent,
            write,
            &target.id,
            json!({"revision":2,"values":{"post_edit":null}}),
        )
        .await;
        assert_eq!(status, StatusCode::FORBIDDEN);
        assert_eq!(denied["error"]["code"], "tools_widening_denied");

        let a = send(
            owner.clone(),
            write,
            &target.id,
            json!({"revision":2,"values":{"commands":true}}),
        );
        let b = send(
            owner.clone(),
            write,
            &target.id,
            json!({"revision":2,"values":{"swarm":true}}),
        );
        let (a, b) = tokio::join!(a, b);
        let (committed, conflict) = if a.0 == StatusCode::OK {
            (a, b)
        } else {
            (b, a)
        };
        assert_eq!(committed.0, StatusCode::OK);
        assert_eq!(committed.1["revision"], 3);
        assert_eq!(conflict.0, StatusCode::CONFLICT);
        assert_eq!(conflict.1["error"]["code"], "revision_conflict");
        assert_eq!(conflict.1["current"], committed.1["override"]);
        assert_eq!(
            store.get_setting(&key).await.unwrap(),
            Some(committed.1["override"].clone())
        );

        // Even if the projected revision is stale, the store CAS must not
        // overwrite a committed document.
        let durable = json!({"schema":1,"revision":4,"commands":true});
        store.put_setting(&key, &durable).await.unwrap();
        let (status, conflict) = send(
            owner.clone(),
            write,
            &target.id,
            json!({"revision":3,"values":{"commands":false}}),
        )
        .await;
        assert_eq!(status, StatusCode::CONFLICT);
        assert_eq!(conflict["current"], durable);
        assert_eq!(
            send(owner.clone(), read, &target.id, Value::Null).await.1["revision"],
            4
        );

        let mut outsider = owner.clone();
        outsider.principal.user_id = "outsider".into();
        outsider.principal.username = "outsider".into();
        let outsider = outsider.observe_permissions(&state.hub).unwrap();
        assert_eq!(
            send(outsider.clone(), read, &target.id, Value::Null)
                .await
                .0,
            StatusCode::NOT_FOUND
        );
        assert_eq!(
            send(
                outsider,
                write,
                &target.id,
                json!({"revision":4,"values":{}})
            )
            .await
            .0,
            StatusCode::NOT_FOUND
        );
        state.hub.set_setting(
            crate::admin::PERMISSIONS_SETTING.into(),
            json!({"default_role":"viewer"}),
        );
        assert_eq!(
            send(
                owner,
                write,
                &target.id,
                json!({"revision":4,"values":{"swarm":true}})
            )
            .await
            .0,
            StatusCode::FORBIDDEN
        );
    }

    #[tokio::test]
    async fn an_unknown_reset_outcome_is_never_a_rejected_receipt() {
        use axum::{Json, http::StatusCode, response::IntoResponse};
        let reply = |status: StatusCode, code: &str| {
            (status, Json(json!({"error":{"code":code,"message":"m"}}))).into_response()
        };
        for (response, receipt) in [
            (
                reply(StatusCode::CONFLICT, "reset_outcome_unknown"),
                "unknown",
            ),
            (reply(StatusCode::CONFLICT, "reset_failed"), "rejected"),
            (Json(json!({"outcome":"reset"})).into_response(), "accepted"),
        ] {
            let value = response_value(response, true).await.unwrap();
            assert_eq!(value["status"], receipt);
        }
    }

    #[test]
    fn every_discovered_operation_has_an_adapter_and_reads_cannot_submit() {
        let mut names = std::collections::HashSet::new();
        for op in catalog::OPERATIONS {
            assert!(names.insert(op.name));
            assert!(
                substate_routes::route_meta(op.name).is_some()
                    || command(op.name).is_some()
                    || matches!(
                        op.name,
                        "operations.receipt"
                            | "usage.refresh"
                            | "sync.read"
                            | "plugins.install"
                            | "plugins.uninstall_plan"
                            | "plugins.uninstall"
                    )
                    || op.name.starts_with("configuration.")
                    || op.name.starts_with("experiments.")
                    || op.name.starts_with("admission."),
                "{}",
                op.name
            );
            if let Some((method, _)) = substate_routes::route_meta(op.name) {
                assert_eq!(op.write, method != "GET", "{}", op.name);
            }
            if command(op.name).is_some() {
                assert!(op.write);
            }
        }
    }
    #[test]
    fn ids_cannot_route_around_the_catalog_and_commands_cannot_inject_tags() {
        for id in ["../x", "x/y", "x?y=1", "x%2fy", ""] {
            assert!(uri("/sessions/{session_id}", &json!({"session_id":id})).is_err());
        }
        assert!(
            uri(
                "/sessions/{session_id}",
                &json!({"session_id":"s","headers":{}})
            )
            .is_err()
        );
        assert!(
            command_value(
                "queue.remove",
                &json!({"session_id":"s","id":"m","type":"delete_session"}),
                "op"
            )
            .is_err()
        );
        assert!(
            command_value(
                "queue.edit",
                &json!({"session_id":"s","id":"m","text":"replace"}),
                "op"
            )
            .is_err()
        );
    }
}
