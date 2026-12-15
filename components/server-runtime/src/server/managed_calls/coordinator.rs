//! Controller-owned grants and the private gateway action handler.
//!
//! A grant is issued for the current parent worker incarnation and installed
//! on the parent's execution Machine. Each forwarded action is accepted only
//! on that Machine's current connection, for the grant installed there, and
//! after `Authority` re-derived from the live parent worker still equals the
//! authority captured at issue. Worker replacement, owner or Provider
//! generation changes and closing the parent therefore revoke the grant.

use super::super::GatewayRetry;
pub(super) use super::super::execution_action;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;
use std::time::{Duration, Instant};

use parking_lot::Mutex;
use serde_json::{Value, json};

use super::super::AppState;
use super::super::agent_tools;
use super::super::background_tasks::CallOrigin;
use crate::machine_control::ConnectionToken;
use crate::machine_protocol::execution;
use crate::managed_calls::authority::Authority;
use crate::managed_calls::lifecycle::{Record, State};
use crate::managed_calls::protocol::{Action, Grant};
use crate::managed_calls::service::Ledger;
use crate::managed_calls::{Conversation, Request};

const RECONCILE_INTERVAL: Duration = Duration::from_secs(2);
/// A finished child conversation stays continuable this long; afterwards its
/// session and snapshot are removed. The parent's call ledger remains.
const CHILD_RETENTION: Duration = Duration::from_secs(3 * 24 * 60 * 60);
const CHILD_REAP_INTERVAL: Duration = Duration::from_secs(60 * 60);
const CHILD_REAP_FIRST_DELAY: Duration = Duration::from_secs(10 * 60);
const CHILD_REAP_BATCH: usize = 32;
const CLOSE_ATTEMPTS: u32 = 5;

struct GrantEntry {
    grant: Grant,
    authority: Authority,
    mcp_epoch: Option<String>,
    installed_on: Option<ConnectionToken>,
    retry_after: Option<GatewayRetry>,
}

mod agent_actions;
mod astra_gate;
mod context_only;
mod fable_gate;
mod observation;
mod preflight;
pub(in crate::server::managed_calls) mod readiness;
pub(super) mod replay;
mod review_routing;
mod signal_risk;
pub use astra_gate::owner_approved_restricted_effort;
pub(in crate::server) use review_routing::resolve_route_models;
pub use review_routing::{resolve_models, shadow_route};
mod limits;
pub(super) mod risk_profile;
mod turn_budget;
pub use observation::touch as touch_code_observation;
pub use observation::{changes as code_changes, head as code_observation_head};
pub(super) use readiness::{child_runtime, child_runtime_pinned, runtime_readiness};
use replay::replay;
pub use turn_budget::creator_grants;
#[cfg(test)]
pub(in crate::server) use turn_budget::current_turn as turn_budget_current_turn;

impl GrantEntry {
    fn accepts_installation(
        &self,
        current: Option<&(Authority, Option<String>)>,
        acknowledged: bool,
        connected: bool,
    ) -> bool {
        acknowledged
            && connected
            && current.is_some_and(|(authority, epoch)| {
                self.authority.accepts(authority) && self.mcp_epoch == *epoch
            })
    }
}

#[cfg(test)]
mod grant_tests;

#[derive(Default)]
pub struct Coordinator {
    // The controller owns the call ledger. Hold through the durable insert only.
    admission: tokio::sync::Mutex<()>,
    observations: observation::Observations,
    grants: Mutex<HashMap<String, GrantEntry>>,
    pub(in crate::server) reconcile_grants: Arc<tokio::sync::Notify>,
    pub runners: Mutex<HashSet<String>>,
    pub changed: tokio::sync::Notify,
    pub approvals: super::approval::Approvals,
    /// Worker epochs user Clears discarded ([`super::cleared_workers`]).
    pub cleared_workers: super::cleared_workers::ClearedWorkers,
    /// Serializes continuation admission against child retirement.
    pub child_lifecycle: tokio::sync::Mutex<()>,
    /// Children being retired: continuation is refused until they close.
    pub retiring: Mutex<HashSet<String>>,
}

const NATIVE_COMMAND_HINT: &str = "a managed call instruction is a task, not a native slash command: start it with text, for example \"Follow the /<command> workflow: ...\", and say what the reviewer or agent should do";

/// Whether an instruction begins (after whitespace) with a native slash
/// command, which no managed call may run.
fn native_command_instruction(instruction: &str) -> bool {
    instruction.trim_start().starts_with('/')
}

/// What `limits` means, served with the values rather than in the resident SDK.
const LIMITS_HELP: &str = "max_per_turn: calls one owner turn of this session may admit (its agent \
    kind's Tools default or this session's Tools override, 1-256); the owner's next message \
    resets it; only the owner may raise it. A spent turn refuses call_limit with \
    error.limit/used/hint: report it, do not retry in the turn. max_concurrent: calls running \
    at once.";

pub fn error(code: &str, admission: &str) -> Value {
    let mut value = json!({"schema":1,"state":"error","error":{"code":code,"admission":admission}});
    if code == "account_busy" {
        value["error"]["retryable"] = json!(true);
    }
    value
}

/// A ledger read failure keeps the schema-1 `capacity` code existing callers
/// retry on; `reason` tells it apart from a read-slot admission refusal.
pub fn ledger_unavailable() -> Value {
    let mut value = error("capacity", "not_submitted");
    value["error"]["reason"] = json!("ledger_unavailable");
    value["error"]["retryable"] = json!(true);
    value
}

/// Current authority for a parent, derived only from Controller state.
pub(super) fn current_authority(
    state: &AppState,
    parent: &str,
) -> Option<(crate::core::SessionMeta, Authority)> {
    current_authority_in(&state.hub, &state.runtime_router, &state.service_id, parent)
}

fn current_authority_in(
    hub: &crate::core::Hub,
    router: &crate::runtime_router::RuntimeRouter,
    service: &str,
    parent: &str,
) -> Option<(crate::core::SessionMeta, Authority)> {
    let info = hub.session_info(parent)?;
    let runtime = router.runtime(&info.meta.machine_id)?;
    let authority = runtime.managed_call_authority(service, &info.meta).ok()?;
    Some((info.meta, authority))
}

impl Coordinator {
    /// Whether a person is still being asked about this request.
    pub fn approval_waiting(&self, parent: &str, request_id: &str) -> bool {
        self.approvals.waiting(parent, request_id)
    }

    pub fn notify(&self) {
        self.changed.notify_waiters();
    }

    /// Reconcile installed grants with live parent workers until shutdown.
    pub fn start(state: &Arc<AppState>) {
        observation::spawn(state);
        let wake = state.managed_calls.reconcile_grants.clone();
        let weak = Arc::downgrade(state);
        tokio::spawn(async move {
            loop {
                let _ = tokio::time::timeout(RECONCILE_INTERVAL, wake.notified()).await;
                let Some(state) = weak.upgrade() else { return };
                if *state.shutdown.borrow() {
                    return;
                }
                reconcile(&state);
            }
        });
        let weak = Arc::downgrade(state);
        tokio::spawn(async move {
            // Controller releases restart this process often; waiting a full
            // interval after each start could postpone retirement forever.
            let mut delay = CHILD_REAP_FIRST_DELAY;
            loop {
                tokio::time::sleep(delay).await;
                delay = CHILD_REAP_INTERVAL;
                let Some(state) = weak.upgrade() else { return };
                if *state.shutdown.borrow() {
                    return;
                }
                reap_expired_children(&state).await;
            }
        });
        super::runner::recover(state);
        super::wait_observation::spawn_reconciliation(state);
        super::approval::spawn_recovery(state);
    }
}

fn reconcile(state: &Arc<AppState>) {
    let coordinator = &state.managed_calls;
    let mut desired: HashMap<String, (Authority, Option<String>)> = HashMap::new();
    for meta in state.hub.session_list() {
        if meta.closing
            || meta.system
            || meta
                .execution_binding
                .as_ref()
                .is_some_and(|binding| binding.managed().is_some())
        {
            continue;
        }
        let Some(runtime) = state.runtime_router.runtime(&meta.machine_id) else {
            continue;
        };
        // A worker a user Clear discarded is never granted again (persisted).
        if let Ok(authority) = runtime.managed_call_authority(&state.service_id, &meta)
            && super::cleared_workers::admitted(state, &meta.id, &authority)
        {
            let epoch = state
                .extensions
                .launches
                .grant_epoch(state, &meta, &authority);
            desired.insert(meta.id, (authority, epoch));
        }
    }
    let mut revoked = Vec::new();
    let mut install = Vec::new();
    {
        let mut grants = coordinator.grants.lock();
        grants.retain(|parent, entry| {
            let keep = desired.get(parent).is_some_and(|(authority, epoch)| {
                entry.authority.accepts(authority) && entry.mcp_epoch == *epoch
            });
            if !keep {
                revoked.push((
                    entry.grant.clone(),
                    entry.authority.placement().machine_id.clone(),
                ));
            }
            keep
        });
        for (parent, (authority, mcp_epoch)) in desired {
            let machine = authority.placement().machine_id.clone();
            let Some((connection, _)) = state.machine_control.connection_protocol(&machine) else {
                continue;
            };
            let entry = grants.entry(parent.clone()).or_insert_with(|| GrantEntry {
                grant: super::super::gateway_grant(parent, mcp_epoch.is_some()),
                authority,
                mcp_epoch,
                installed_on: None,
                retry_after: None,
            });
            let installed = entry
                .installed_on
                .as_ref()
                .is_some_and(|token| token.same(&connection));
            if !installed
                && let Some(attempt) = GatewayRetry::schedule(
                    &mut entry.retry_after,
                    &entry.grant,
                    connection,
                    &state.machine_control,
                    &coordinator.reconcile_grants,
                )
            {
                install.push(attempt);
            }
        }
    }
    for (grant, machine) in revoked {
        super::super::revoke_gateway(state, machine, grant);
    }
    for (attempt, reservation) in install {
        let state = Arc::clone(state);
        tokio::spawn(async move {
            let parent = &attempt.grant.parent_session_id;
            let registered = || {
                let grants = state.managed_calls.grants.lock();
                grants
                    .get(parent)
                    .and_then(|e| e.retry_after.as_ref())
                    .is_some_and(|retry| retry.pending(&attempt))
            };
            let control = &state.machine_control;
            let acknowledged = attempt
                .install(control, &state.service_id, reservation, registered)
                .await;
            let current = current_authority(&state, parent)
                .filter(|(_, authority)| {
                    super::cleared_workers::admitted(&state, parent, authority)
                })
                .map(|(meta, authority)| {
                    let launches = &state.extensions.launches;
                    let epoch = launches.grant_epoch(&state, &meta, &authority);
                    (authority, epoch)
                });
            let retry = {
                let mut grants = state.managed_calls.grants.lock();
                let Some(entry) = grants.get_mut(parent).filter(|e| e.grant == attempt.grant)
                else {
                    return;
                };
                let accepted = entry.accepts_installation(
                    current.as_ref(),
                    acknowledged,
                    state.machine_control.is_current(&attempt.connection),
                );
                GatewayRetry::finish(
                    &mut entry.retry_after,
                    &attempt,
                    &mut entry.installed_on,
                    accepted,
                )
            };
            if let Some(deadline) = retry {
                let wake = state.managed_calls.reconcile_grants.clone();
                drop(state);
                tokio::time::sleep_until(deadline).await;
                wake.notify_one();
            }
        });
    }
}

fn rejected(category: &'static str) -> &'static str {
    tracing::debug!(category, "managed gateway authorization rejected");
    match category {
        "installation_pending" | "installation_connection_mismatch" => "gateway_unavailable",
        _ => "permission_denied",
    }
}

fn registered<'a>(
    entry: Option<&'a GrantEntry>,
    connection: &ConnectionToken,
    grant: &Grant,
) -> Result<&'a GrantEntry, &'static str> {
    let entry = entry.ok_or_else(|| rejected("registry_missing"))?;
    if connection.is_retired() {
        return Err(rejected("connection_retired"));
    }
    if entry.grant != *grant
        || entry.authority.placement().machine_id != connection.machine_id()
        || !grant.validate()
    {
        return Err(rejected("grant_mismatch"));
    }
    Ok(entry)
}

fn check_grant(
    entry: Option<&GrantEntry>,
    connection: &ConnectionToken,
    grant: &Grant,
    current: &Authority,
    admitted: bool,
    epoch: Option<String>,
) -> Result<(), &'static str> {
    let entry = registered(entry, connection, grant)?;
    if !entry.authority.accepts(current) {
        return Err(rejected("authority_changed"));
    }
    if !admitted {
        return Err(rejected("worker_cleared"));
    }
    if grant.mcp && epoch != entry.mcp_epoch {
        return Err(rejected("mcp_epoch_changed"));
    }
    match &entry.installed_on {
        Some(token) if token.same(connection) => Ok(()),
        Some(_) => Err(rejected("installation_connection_mismatch")),
        None => Err(rejected("installation_pending")),
    }
}

/// Check the registry before live lookups and again before returning authority.
pub fn authorize(
    state: &AppState,
    connection: &ConnectionToken,
    grant: &Grant,
) -> Result<(crate::core::SessionMeta, Ledger), &'static str> {
    if !state.machine_control.is_current(connection) {
        return Err(rejected("connection_retired"));
    }
    let parent = &grant.parent_session_id;
    let grants = &state.managed_calls.grants;
    registered(grants.lock().get(parent), connection, grant)?;
    let (meta, current) =
        current_authority(state, parent).ok_or_else(|| rejected("authority_unavailable"))?;
    let admitted = super::cleared_workers::admitted(state, parent, &current);
    let launches = &state.extensions.launches;
    let epoch = grant
        .mcp
        .then(|| launches.grant_epoch(state, &meta, &current))
        .flatten();
    check_grant(
        grants.lock().get(parent),
        connection,
        grant,
        &current,
        admitted,
        epoch,
    )?;
    let store = state.store.clone().ok_or("capacity")?;
    let ledger =
        Ledger::for_parent(store, &state.service_id, &meta).map_err(|_| "permission_denied")?;
    Ok((meta, ledger))
}

/// The parent's live MCP grant and the execution connection it was
/// acknowledged on: what a view scope relays under (docs/widget-apps-mcp.md §7).
pub fn mcp_parent(state: &AppState, parent: &str) -> Option<(Grant, ConnectionToken)> {
    let (grant, connection) = {
        let grants = state.managed_calls.grants.lock();
        let entry = grants.get(parent).filter(|entry| entry.grant.mcp)?;
        (entry.grant.clone(), entry.installed_on.clone()?)
    };
    authorize(state, &connection, &grant)
        .is_ok()
        .then_some((grant, connection))
}

/// Report only a live grant acknowledged on its original execution connection.
pub fn mcp_ready(state: &AppState, parent: &str) -> bool {
    mcp_parent(state, parent).is_some()
}

/// Handle one forwarded gateway action.
pub async fn handle(
    state: &Arc<AppState>,
    connection: &ConnectionToken,
    grant: Grant,
    action: Action,
) -> Value {
    if action.validate().is_err() {
        return error("invalid_contract", "not_submitted");
    }
    if matches!(action, Action::AgentInvoke { .. }) && !grant.agent_actions {
        return error("unsupported_capability", "not_submitted");
    }
    // Before the grant is checked: a widget write commits only while no
    // user Clear began since (`Hub::clear_epoch`), and one that finished
    // before this point replaced the worker the grant below must match.
    let clear_epoch = state.hub.clear_epoch(&grant.parent_session_id);
    let (meta, ledger) = match authorize(state, connection, &grant) {
        Ok(authorized) => authorized,
        // Authorization precedes admission, so a refusal proves non-admission.
        Err(code) => return error(code, "not_submitted"),
    };
    if !super::super::automations::coordinator_action_allowed(&meta, &action) {
        return error("automation_scope_denied", "not_submitted");
    }
    if let Action::Mcp { request } = action {
        return super::super::mcp_bindings::relay::handle(state, connection, &grant, *request)
            .await;
    }
    dispatch(
        state,
        connection,
        &meta,
        &ledger,
        &grant,
        action,
        clear_epoch,
    )
    .await
}

/// Act for an already authorized parent: Agent API actions, then calls.
async fn dispatch(
    state: &Arc<AppState>,
    connection: &ConnectionToken,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    grant: &Grant,
    action: Action,
    clear_epoch: Option<crate::core::ClearEpoch>,
) -> Value {
    match action {
        Action::Mcp { .. } => error("invalid_contract", "not_submitted"),
        action @ (Action::AgentStatus {} | Action::AgentInvoke { .. }) => {
            agent_actions::dispatch(state, connection, meta, ledger, grant, action, clear_epoch)
                .await
        }
        Action::AgentRead {
            code,
            language,
            format,
            timeout_ms,
        } => {
            state
                .agent_api
                .read(
                    state,
                    connection,
                    grant,
                    meta,
                    ledger,
                    super::super::agent_api_bridge::AgentApiProgram {
                        code,
                        typescript: language.as_deref() != Some("js"),
                        module: format.as_deref() == Some("module"),
                        timeout_ms: timeout_ms.unwrap_or(crate::agent_api::DEFAULT_TIMEOUT_MS),
                    },
                )
                .await
        }
        action => dispatch_calls(state, meta, ledger, action).await,
    }
}

/// The managed-call actions alone. Agent API programs observe calls through
/// this, never through [`dispatch`], so a program cannot start another one.
pub async fn dispatch_calls(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    action: Action,
) -> Value {
    dispatch_calls_from(state, meta, ledger, action, &CallOrigin::Gateway).await
}

/// [`dispatch_calls`] for a caller with a structured identity the accepted
/// Call's transcript anchor links back to (an MCP `calls.start`).
pub async fn dispatch_calls_from(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    action: Action,
    origin: &CallOrigin,
) -> Value {
    dispatch_calls_with_options(state, meta, ledger, action, origin, false).await
}

/// [`dispatch_calls_from`] with optional interactive owner-approval opt-in
/// (`ask: true`) for restricted presets such as Codex Astra Max.
pub async fn dispatch_calls_with_options(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    action: Action,
    origin: &CallOrigin,
    ask: bool,
) -> Value {
    if state.hub.is_orchestrated_child(&meta.id) {
        return error("orchestrated_child_calls_forbidden", "not_submitted");
    }
    match super::super::superagent::restricted(state, meta).await {
        Ok(false) => {}
        Ok(true) => return error("superagent_scope_denied", "not_submitted"),
        Err(code) => return error(code, "not_submitted"),
    }
    if let Err(refusal) = limits::authorize(state, meta, &action).await {
        return refusal;
    }
    match action {
        Action::Capabilities {} => capabilities(state, meta, ledger).await,
        // A task, never a native slash command: Claude's managed runtime ends
        // its process on one (the child crashes and the call fails as
        // provider_error), and no Provider may run a native command for a
        // managed call. Refused before anything starts, with a fixed hint.
        Action::Start { request, .. } if native_command_instruction(&request.instruction) => {
            let mut refused = error("invalid_instruction", "not_submitted");
            refused["error"]["hint"] = json!(NATIVE_COMMAND_HINT);
            refused
        }
        Action::Start {
            provider,
            request,
            wait_ms,
            preset,
        } => {
            start(
                state,
                meta,
                ledger,
                &provider,
                *request,
                wait_ms,
                preset.as_deref(),
                (origin, ask),
            )
            .await
        }
        Action::Inspect { call_id } => match ledger.inspect(&call_id).await {
            Ok(Some(record)) => super::runner::outcome::envelope_with_notice(state, &record).await,
            Ok(None) => error("not_found", "not_submitted"),
            Err(_) => ledger_unavailable(),
        },
        Action::Observe { request_id } => match ledger.observe(&request_id).await {
            Ok(Some(record)) => super::runner::outcome::envelope_with_notice(state, &record).await,
            Ok(None) => error("not_found", "not_submitted"),
            Err(_) => ledger_unavailable(),
        },
        Action::Wait {
            call_id,
            timeout_ms,
        } => match wait(state, ledger, &call_id, timeout_ms).await {
            Some(record) => super::runner::outcome::envelope_with_notice(state, &record).await,
            None => error("not_found", "not_submitted"),
        },
        Action::Result { call_id } => {
            super::notice_delivery::dispatch_result_action(state, ledger, &call_id).await
        }
        Action::Cancel { call_id } => cancel(state, ledger, &call_id).await,
        Action::Mcp { .. }
        | Action::AgentStatus {}
        | Action::AgentRead { .. }
        | Action::AgentInvoke { .. } => error("invalid_contract", "not_submitted"),
    }
}

async fn wait(state: &AppState, ledger: &Ledger, call: &str, timeout_ms: u64) -> Option<Record> {
    let deadline = tokio::time::Instant::now() + Duration::from_millis(timeout_ms);
    loop {
        let notified = state.managed_calls.changed.notified();
        let record = ledger.inspect(call).await.ok()??;
        if record.state.terminal() || tokio::time::Instant::now() >= deadline {
            return Some(record);
        }
        let _ = tokio::time::timeout_at(
            deadline.min(tokio::time::Instant::now() + Duration::from_secs(2)),
            notified,
        )
        .await;
    }
}

/// On-demand native capability discovery. No reviewer prompt, preset catalog,
/// quota refresh or external Provider request is needed to ask for an image.
pub async fn image_capabilities(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    capability: &str,
    if_revision: Option<&str>,
) -> Value {
    let profile = cowboy_provider_sdk::ManagedRuntimeProfile::ImageV1;
    if !profile.capabilities().contains(&capability) {
        return error("unsupported_capability", "not_submitted");
    }
    let policy = agent_tools::admitted_calls(state, meta).await;
    let mut providers = Vec::new();
    for provider in agent_tools::CALL_TARGETS
        .into_iter()
        .filter(|provider| !agent_tools::context_only(provider))
    {
        let target = policy
            .targets
            .iter()
            .find(|target| target.agent == provider);
        let (runtime, readiness) = child_runtime(
            state,
            meta.owner_user_id.as_deref(),
            &ledger.placement().machine_id,
            Some(meta.machine_id.as_str()),
            provider,
            profile,
        )
        .await;
        let reason =
            agent_tools::image_refusal(&policy, &meta.provider, provider).or(readiness.reason);
        providers.push(
            json!({"id":provider,"available":reason.is_none() && readiness.available,
            "reason":reason,"runtime_machine_id":runtime,
            "version":readiness.generation.as_ref().map(|g| &g.version),
            "generation":readiness.generation.as_ref().map(|g| &g.digest),
            "preset":target.and_then(|t| t.preset.as_ref())}),
        );
    }
    let mut value = json!({"capability":capability,"providers":providers,
        "action":"calls.start","receipt_domain":"calls",
        "input":{"instruction":"required","files":"up to 4 relative PNG/JPEG/WebP paths; only these are copied",
            "child_session_id":"optional: continue this parent's image conversation; edit needs files or continuation",
            "provider":"auto or an available provider","preset":"optional signed preset"},
        "output":"calls.result: verified artifacts with path on execution machine; no inline bytes",
        "limits":{"max_images":crate::managed_calls::media::MAX_IMAGES,"max_image_bytes":crate::managed_calls::media::MAX_IMAGE_BYTES},
        "availability":"installed signed capability; native availability and quota are checked by the Provider at execution"});
    let revision = crate::managed_calls::canonical_digest(&value);
    if if_revision == Some(revision.as_str()) {
        return json!({"revision":revision,"unchanged":true});
    }
    value["revision"] = json!(revision);
    value
}

fn native_capabilities_of(
    state: &AppState,
    provider: &str,
    readiness: &readiness::ProviderReadiness,
) -> Vec<&'static str> {
    readiness
        .generation
        .as_ref()
        .and_then(|g| {
            state
                .provider_catalog
                .package(provider, &g.version, &g.digest)
        })
        .map(|p| {
            p.manifest
                .runtime
                .managed_profiles
                .keys()
                .flat_map(|profile| profile.capabilities().iter().copied())
                .collect()
        })
        .unwrap_or_default()
}

#[allow(clippy::too_many_arguments)]
fn provider_capability_entry(
    provider: &str,
    target: Option<&agent_tools::CallTarget>,
    readiness: &readiness::ProviderReadiness,
    runtime: String,
    available: bool,
    reason: Option<&str>,
    native_capabilities: Vec<&str>,
    runnable_presets: &Value,
    named: &mut Vec<crate::provider_account::ProviderAccountId>,
) -> Value {
    json!({
            "id": provider,
            "alias": match provider { "codex" => "codex", "claude-code" => "claude", other => other },
            "available": available,
            "native_capabilities":native_capabilities,
            "runtime_machine_id": available.then_some(runtime),
            "reason": reason,
            "version": readiness.generation.as_ref().map(|generation| &generation.version),
            "preset": target.and_then(|target| target.preset.as_ref()),
            "options": target.and_then(|target| target.options.as_ref()),
            // A named default's own usage; a retired legacy card has none.
            "quota_account": if readiness.account.is_default() { None } else { named.push(readiness.account.clone()); Some(readiness.account.as_str().to_owned()) },
            // `--preset` choices; the session's Tools choose otherwise.
            "presets": runnable_presets,
            "access": ["read-only"],
            "output": if readiness.structured_output { json!(["text","json_schema"]) } else { json!(["text"]) },
            "conversation": ["fresh","continue"],
    })
}

async fn capabilities(state: &AppState, meta: &crate::core::SessionMeta, ledger: &Ledger) -> Value {
    let placement = ledger.placement();
    let policy = agent_tools::admitted_calls(state, meta).await;
    let skills = match super::super::cowboy_skills::read_session(state, meta).await {
        Ok(skills) => skills,
        Err(code) => return error(code, "not_submitted"),
    };
    let mut providers = Vec::new();
    let mut read_only_providers = Vec::new();
    let mut context_providers = Vec::new();
    let history_capable = context_only::history_capable(state, &placement.machine_id);
    let mut image_providers = Vec::new();
    let mut named = Vec::new();
    for provider in context_only::discoverable() {
        let target = policy
            .targets
            .iter()
            .find(|target| target.agent == provider);
        let (runtime, readiness) = child_runtime(
            state,
            meta.owner_user_id.as_deref(),
            &placement.machine_id,
            Some(meta.machine_id.as_str()),
            provider,
            cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        )
        .await;
        // The session's policy decides first; readiness explains the rest.
        let targeted = target.is_some();
        let reason = context_only::policy_reason(&policy, &meta.provider, provider, targeted)
            .or(readiness.reason);
        let available = reason.is_none() && readiness.available;
        let native_capabilities = native_capabilities_of(state, provider, &readiness);
        let context = agent_tools::context_only(provider);
        if available {
            read_only_providers.push(provider);
        }
        if readiness.available
            && history_capable
            && context_only::serves_context_asks(&policy, &meta.provider, provider, targeted)
        {
            context_providers.push(provider);
        }
        // Through the image profile, as scoped discovery and admission do: a
        // Machine can run read-only work and still refuse images.
        if !context
            && native_capabilities.contains(&"image.generate")
            && agent_tools::image_refusal(&policy, &meta.provider, provider).is_none()
            && readiness::images_run(state, meta, &placement.machine_id, provider).await
        {
            image_providers.push(provider);
        }
        // What admission ranks: the generation this runtime would launch.
        let runnable_presets = readiness.presets(state, provider);
        let mut entry = provider_capability_entry(
            provider,
            target,
            &readiness,
            runtime,
            available,
            reason,
            native_capabilities,
            &runnable_presets,
            &mut named,
        );
        let q_snap = review_routing::account_quota(state, meta, &readiness.account).await;
        let q_ref = q_snap.as_ref().map(|(q, now)| (q, *now));
        if let (Value::Object(fields), Value::Object(review)) = (
            &mut entry,
            review_routing::review_fields(
                state,
                meta,
                provider,
                &runnable_presets,
                &policy,
                available,
                q_ref,
                skills.review.as_ref(),
            ),
        ) {
            fields.extend(review);
        }
        if context {
            context_only::restrict(
                &mut entry,
                targeted,
                readiness.structured_output,
                readiness.managed_continue,
                history_capable,
            );
        }
        providers.push(entry);
    }
    let quota = review_routing::quota_evidence(state, meta, &named).await;
    // Account observations must not outlive the parent/user permission that
    // was checked before the readiness and cache awaits.
    if let Err(code) = super::super::cowboy_skills::resolve_skills_owner(state, meta).await {
        return error(code, "not_submitted");
    }
    let mut value = json!({
        "schema": 1,
        "state": "ok",
        "enabled": policy.enabled,
        "default": policy.default,
        "review_selection": super::selection::GUIDANCE,
        "round_budgets": super::selection::round_budgets(skills.review.as_ref()),
        "routing_source": if skills.review.is_some() {"skills"} else {"legacy_tools"},
        "skills_revision": skills.revision,
        "astra_max_requires_user_approval": true,
        "fable_requires_user_request": true,
        "review_preferences": policy.review,
        "review_input_reuse": true,
        "routing_resolver": 2,
        "quota": quota,
        "providers": providers,
        "capabilities": [
            {"id": "read_only", "tasks": ["review", "design_review", "analysis"],
             "enabled": policy.enabled, "providers": read_only_providers},
            context_only::capability(&policy, &context_providers),
            {"id": "image", "tasks": ["image.generate", "image.edit"],
             "enabled": policy.enabled && policy.images, "self": policy.self_images,
             "providers": image_providers},
        ],
        "purposes": ["review","design_review","analysis"],
        "limits": {
            "max_request_bytes": crate::managed_calls::MAX_REQUEST_BYTES,
            "max_wait_ms": crate::managed_calls::protocol::MAX_WAIT_MS,
            "max_context_files": 32,
            "max_concurrent": policy.max_concurrent,
            "max_per_turn": policy.max_per_turn,
        },
        "limits_help": LIMITS_HELP,
        "placement": {
            "runtime_machine_id": meta.machine_id,
            "machine_id": placement.machine_id,
            "workspace_id": placement.workspace_id,
            // The default snapshot root; `context.root` may name another work
            // tree of a repository registered on this Machine.
            "cwd": placement.cwd,
        },
    });
    review_routing::project_auto_routes(
        &mut value,
        &policy,
        &meta.provider,
        skills.review.is_some(),
    );
    review_routing::compact_capabilities_payload(value)
}

/// The parent-owned child of a continued conversation (`None` for a fresh one),
/// or the refusal of a child that cannot continue.
async fn continued_child(
    state: &AppState,
    ledger: &Ledger,
    conversation: &Conversation,
) -> Result<Option<crate::core::SessionMeta>, Value> {
    let Conversation::Continue { child_session_id } = conversation else {
        return Ok(None);
    };
    match ledger.child(child_session_id).await {
        Ok(Some(_)) => {}
        Ok(None) => return Err(error("conversation_unavailable", "not_submitted")),
        Err(_) => return Err(error("capacity", "not_submitted")),
    }
    match state.hub.session_info(child_session_id) {
        // It ran on a retired card: continue in a new agent instead.
        Some(child)
            if super::super::provider_accounts::retirement::session_retired(
                &state.accounts,
                &child.meta,
            ) =>
        {
            Err(error("named_account_required", "not_submitted"))
        }
        Some(child)
            if !child.meta.closing
                && readiness::child_has_resumable_native_id(state, &child.meta) =>
        {
            Ok(Some(child.meta))
        }
        _ => Err(error("conversation_unavailable", "not_submitted")),
    }
}

#[allow(clippy::too_many_arguments)] // The admission inputs plus the anchor's origin.
async fn start(
    state: &Arc<AppState>,
    meta: &crate::core::SessionMeta,
    ledger: &Ledger,
    requested: &str,
    request: Request,
    wait_ms: u64,
    preset: Option<&str>,
    (origin, ask): (&CallOrigin, bool),
) -> Value {
    // The caller's gateways time this exchange from its receipt; approval,
    // readiness and admission spend the same budget as the observation.
    let selected = crate::server::agents::calls::active();
    if request
        .labels
        .contains_key(crate::server::agents::calls::LABEL)
        && selected.is_none()
    {
        return error("invalid_contract", "not_submitted");
    }
    let deadline = tokio::time::Instant::now() + Duration::from_millis(wait_ms);
    // A repeated request id observes the original call, even if the Provider
    // has since become unavailable or the policy changed; conflicting inputs
    // are refused.
    if let Some(reply) =
        limits::existing(state, ledger, (requested, preset, &request, deadline)).await
    {
        return reply;
    }
    // A new call on a selected Agent's Account needs the owner's allow. This
    // follows the receipt lookup so retrying an already accepted call still
    // observes it after the owner switches the Account to owner-started only.
    if let Some(refusal) =
        crate::server::agents::initiated::selected_call_refusal(state, meta, selected.as_ref())
            .await
    {
        return refusal;
    }
    // What the caller submitted: the replay of a repeated request id matches
    // against it, not against the agent a continuation resolves below.
    let submitted = requested;
    let policy = agent_tools::admitted_calls(state, meta).await;
    let mandatory = match Box::pin(crate::server::agents::policy::current(state, &meta.id)).await {
        Ok(policy) => policy.is_some(),
        Err(_) => return error("policy_unavailable", "not_submitted"),
    };
    // Before any approval: a person changes this in Tools, and neither Allow
    // once nor Allow for session may override it.
    if let Some(code) = agent_tools::capability_refusal(&policy, request.purpose.is_image()) {
        return error(code, "not_submitted");
    }
    if let Err(refusal) = signal_risk::admit_review_risk(state, meta, ledger, &request).await {
        return refusal;
    }
    let own_family = agent_tools::own_family(&policy, &request);
    let continued = match continued_child(state, ledger, &request.conversation).await {
        Ok(continued) => continued,
        Err(refusal) => return refusal,
    };
    let requested = match &continued {
        Some(child) if requested == agent_tools::AUTO || requested == child.provider => {
            child.provider.as_str()
        }
        Some(_) => return error("conversation_unavailable", "not_submitted"),
        None => requested,
    };
    let choice = context_only::resolve(state, ledger, &policy, &meta.provider, requested, &request);
    let (mut targets, selection) = match choice
        .unwrap_or_else(|| agent_tools::choose(&policy, &meta.provider, requested, own_family))
    {
        agent_tools::Choice::Candidates { targets, selection } => (targets, selection),
        agent_tools::Choice::Refused(code @ ("calls_disabled" | "policy_denied")) => {
            if mandatory {
                return error("mandatory_policy_denied", "not_submitted");
            }
            let agents = (submitted, requested);
            match await_approval(state, meta, &policy, agents, preset, &request, code).await {
                Ok(admitted) => admitted,
                Err(refusal) => return refusal,
            }
        }
        agent_tools::Choice::Refused(code) | agent_tools::Choice::Closed(code) => {
            return error(code, "not_submitted");
        }
    };
    if continued.is_some() {
        targets.truncate(1);
    }
    // An explicit preset names one of that agent's signed presets; a continued
    // conversation keeps the configuration its child already has.
    if let Some(preset) = preset {
        if continued.is_some() {
            return error("invalid_contract", "not_submitted");
        }
        for target in &mut targets {
            target.preset = Some(preset.to_owned());
            target.options = None;
        }
    }
    let retry = (submitted, preset, &request, deadline);
    let skill_config =
        match review_routing::config_for_request(state, meta, &request, preset, &targets).await {
            Ok(config) => config,
            Err(refusal) => return replay::or_refuse(state, ledger, retry, refusal).await,
        };
    // Recount under the admission lock after all asynchronous target checks.
    let owner_turn =
        match turn_budget::admit(&state.hub, state.store.as_ref(), &meta.id, &policy).await {
            Ok(turn) => turn,
            Err(refusal) => return replay::or_refuse(state, ledger, retry, refusal).await,
        };
    let admission_ctx = review_routing::CallAdmissionCtx::new(origin, submitted, ask);
    let (target, generation) = match review_routing::prepare_target(
        state,
        meta,
        ledger,
        &request,
        targets,
        continued.as_ref(),
        (&policy.review, owner_turn),
        preset,
        skill_config.as_ref(),
        requested == agent_tools::AUTO && policy.default == agent_tools::AUTO,
        &admission_ctx,
    )
    .await
    {
        Ok(ready) => ready,
        Err(refused) => return replay::or_refuse(state, ledger, retry, refused).await,
    };
    let routed = selected.as_ref().is_some_and(|b| b.route.is_some());
    if selected.as_ref().is_some_and(|b| {
        !crate::server::agents::routes::admits_call(state, b, &target, generation.as_ref())
    }) {
        return error("agent_conflict", "not_submitted");
    }
    let call_id = &admission_ctx.call_id;
    let child_id = state.supervisor.reserve_session_id();
    let serial = match limits::reserve(
        state,
        meta,
        ledger,
        retry,
        &target.agent,
        owner_turn,
        mandatory,
    )
    .await
    {
        Ok(guard) => guard,
        Err(reply) => return reply,
    };
    let choice = crate::managed_calls::service::Choice {
        preset: target.recorded_preset(),
        selection,
        generation: generation.filter(|_| routed || request.purpose.is_review()),
        owner_turn: Some(owner_turn),
    };
    let fence = match preflight::admission_fence(state, &request.conversation).await {
        Ok(fence) => fence,
        Err(refusal) => return refusal,
    };
    let admission = preflight::admit(
        &state.machine_control,
        meta,
        ledger,
        &target.agent,
        &request,
        (call_id, &child_id),
        &choice,
    )
    .await;
    // The inserted call now protects its child; never hold the fence while
    // waiting for the call to start or replaying a racing admission.
    drop(fence);
    drop(serial);
    let record = match admission {
        Ok(record) => record,
        Err(preflight::AdmitError::Preflight(refusal)) => {
            return replay::or_refuse(state, ledger, retry, refusal).await;
        }
        Err(preflight::AdmitError::Ledger(error_detail)) => {
            return replay::admit_error(
                state,
                ledger,
                &error_detail.to_string(),
                (submitted, preset),
                &request,
                deadline,
            )
            .await;
        }
    };
    // I8: one transcript anchor per accepted Call, after the ledger commit. A
    // crash before this push is repaired at the next start. Only the admission
    // that inserted the record writes it: an identical concurrent admission
    // observes the same record and must not replace its provenance.
    if record.call_id == *call_id {
        review_routing::note_admitted_route(
            state, meta, &record, &request, submitted, preset, origin,
        )
        .await;
    } else {
        super::runner::ensure_runner(state, &record);
    }
    state.managed_calls.notify();
    envelope(&wait_started(state, ledger, &record, deadline).await)
}

/// A policy refusal becomes a question for the session's person: the agent
/// keeps resubmitting this request while it waits, and the parent's viewers
/// see one prompt to allow it once, for the session, or decline it.
async fn await_approval(
    state: &AppState,
    meta: &crate::core::SessionMeta,
    policy: &agent_tools::CallsPolicy,
    (submitted, resolved): (&str, &str),
    preset: Option<&str>,
    request: &Request,
    code: &'static str,
) -> Result<(Vec<agent_tools::CallTarget>, &'static str), Value> {
    let approvals = &state.managed_calls.approvals;
    let (gate, id) = super::approval::gate_policy(
        state,
        &meta.id,
        request,
        (submitted, resolved),
        preset,
        code,
    )
    .await?;
    let requested = resolved;
    match gate {
        super::approval::Gate::Declined => Err(error("calls_declined", "not_submitted")),
        super::approval::Gate::Conflict => Err(super::approval::conflict(id.as_deref())),
        super::approval::Gate::Pending => {
            state
                .hub
                .record_occurrence(crate::task_notifications::Occurrence::approval(
                    &meta.id,
                    &request.request_id,
                ));
            state
                .hub
                .broadcast_call_approval(&meta.id, approvals.view(&meta.id, &meta.provider));
            let mut refusal = error(code, "not_submitted");
            refusal["approval"] = json!("pending");
            Err(refusal)
        }
        super::approval::Gate::Approved => {
            let once = agent_tools::allow_once(policy.clone(), &meta.provider, requested);
            match agent_tools::choose(
                &once,
                &meta.provider,
                requested,
                agent_tools::own_family(&once, request),
            ) {
                agent_tools::Choice::Candidates { targets, selection } => Ok((targets, selection)),
                agent_tools::Choice::Refused(code) | agent_tools::Choice::Closed(code) => {
                    Err(error(code, "not_submitted"))
                }
            }
        }
    }
}

/// Bounded initial observation: return once the call left the launch
/// phases, reached a terminal state, or the wait elapsed.
async fn wait_started(
    state: &AppState,
    ledger: &Ledger,
    record: &Record,
    deadline: tokio::time::Instant,
) -> Record {
    let mut current = record.clone();
    loop {
        let notified = state.managed_calls.changed.notified();
        if let Ok(Some(record)) = ledger.inspect(&current.call_id).await {
            current = record;
        }
        if current.state.terminal() || tokio::time::Instant::now() >= deadline {
            return current;
        }
        let _ = tokio::time::timeout_at(
            deadline.min(tokio::time::Instant::now() + Duration::from_secs(2)),
            notified,
        )
        .await;
    }
}

async fn cancel(state: &Arc<AppState>, ledger: &Ledger, call: &str) -> Value {
    match cancel_call(state, &ledger.placement().parent_session_id, call).await {
        Some(record) => envelope(&record),
        None => error("not_found", "not_submitted"),
    }
}

/// Record a durable stop request (or cancel a call that never launched).
/// Idempotent: a terminal or already stopping call is returned unchanged.
pub async fn cancel_call(state: &Arc<AppState>, parent: &str, call: &str) -> Option<Record> {
    let store = state.store.as_ref()?;
    for _ in 0..8 {
        let record = store.managed_call(parent, call).await.ok()??;
        if record.state.terminal() || record.cancel_requested_at_ms.is_some() {
            super::runner::ensure_runner(state, &record);
            return Some(record);
        }
        let mut next = record.clone();
        next.revision += 1;
        next.updated_at_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(record.updated_at_ms);
        next.cancel_requested_at_ms = Some(next.updated_at_ms);
        if record.state == State::Queued {
            next.state = State::Cancelled;
            next.finished_at_ms = Some(next.updated_at_ms);
        }
        if store.advance_managed_call(&record, &next).await.ok()? {
            super::runner::outcome::record(&next, &state.hub);
            if next.state.terminal() {
                super::wait_observation::settled(state, &next);
                super::runner::outcome::notify_parent(state, &next).await;
            }
            // Runner alone withdraws running calls' queued prompts to avoid Stopping races.
            super::runner::ensure_runner(state, &next);
            state.managed_calls.notify();
            return Some(next);
        }
    }
    None
}

/// The Stopping and Cancelled records of a running call whose prompt was
/// withdrawn before any worker saw it.
pub fn unstarted_cancellation(running: &Record) -> Vec<Record> {
    let mut steps = Vec::with_capacity(2);
    let mut current = running.clone();
    for phase in [State::Stopping, State::Cancelled] {
        let mut next = current.clone();
        next.state = phase;
        next.revision = current.revision + 1;
        next.updated_at_ms = chrono::Utc::now()
            .timestamp_millis()
            .max(current.updated_at_ms);
        if phase.terminal() {
            next.finished_at_ms = Some(next.updated_at_ms);
        }
        steps.push(next.clone());
        current = next;
    }
    steps
}

/// Where a managed child lives: its parent and the Machine holding its
/// snapshot (and a remote child's environment).
fn child_location(meta: &crate::core::SessionMeta) -> Option<(String, String)> {
    let binding = meta.execution_binding.as_ref()?;
    let identity = binding.managed()?;
    // The snapshot (and a remote child's environment) is on the execution
    // Machine; a remote child's worker is stopped on its runtime Machine.
    let execution_machine = match binding.managed_child() {
        Some(local) => local.machine_id,
        None => binding.decode().ok()?.environment.machine_id,
    };
    Some((identity.parent_session_id, execution_machine))
}

/// Delete one managed child conversation. An active call keeps its child; the
/// call ledger (and its result summary) belongs to the parent and remains.
pub fn delete_child(state: &Arc<AppState>, child: &str) -> Result<(), String> {
    let info = state
        .hub
        .session_info(child)
        .ok_or("Session no longer exists")?;
    child_location(&info.meta).ok_or("Not a managed child")?;
    if state.store.is_none() {
        return Err("Managed calls require durable storage".to_owned());
    }
    let state = Arc::clone(state);
    let child = child.to_owned();
    // Deletion consults durable call state first, so it runs asynchronously
    // like other target-owned closures.
    tokio::spawn(async move {
        if matches!(
            retire_child(&state, &child, |_| true).await,
            Retirement::Active
        ) {
            state.hub.broadcast_error(
                Some(child.clone()),
                "Cancel this child's managed call before deleting it".to_owned(),
            );
        }
    });
    Ok(())
}

enum Retirement {
    Closed,
    /// Its newest call is active, or not yet eligible for retirement.
    Active,
    /// Marked retiring; the snapshot is not confirmed closed yet.
    Pending,
}

/// Retire one child when the eligibility check accepts its newest terminal
/// call.
///
/// Under the child lifecycle fence this rechecks the newest call and marks the
/// child retiring, so continuation admission (which holds the same fence while
/// it inserts) either sees the mark and refuses, or wins and makes the newest
/// call active. The session is removed only after its Machine confirms the
/// snapshot is closed; otherwise it stays retiring and a later sweep retries.
async fn retire_child(
    state: &Arc<AppState>,
    child: &str,
    eligible: impl Fn(&Record) -> bool,
) -> Retirement {
    let Some(store) = state.store.clone() else {
        return Retirement::Active;
    };
    let Some((parent, machine)) = state
        .hub
        .session_info(child)
        .and_then(|info| child_location(&info.meta))
    else {
        return Retirement::Active;
    };
    {
        let _fence = state.managed_calls.child_lifecycle.lock().await;
        let retiring = state.managed_calls.retiring.lock().contains(child);
        if !retiring {
            match store.managed_child(&parent, child).await {
                Ok(Some(record)) if record.state.terminal() && eligible(&record) => {}
                Ok(None) => {}
                _ => return Retirement::Active,
            }
            state.managed_calls.retiring.lock().insert(child.to_owned());
        }
    }
    state.supervisor.delete_session(child);
    // Retry only explicit refusals (another holder of the child lock). A
    // transport error or timeout may leave the first close still queued on
    // the Machine; adding more would only pile up behind it.
    for attempt in 0..CLOSE_ATTEMPTS {
        match execution_action(
            state,
            &machine,
            execution::Action::CloseManagedChild {
                child_session_id: child.to_owned(),
            },
        )
        .await
        {
            Ok(execution::Response::Closed) => {
                state.hub.delete_session(child);
                state.managed_calls.retiring.lock().remove(child);
                return Retirement::Closed;
            }
            Ok(_) if attempt + 1 < CLOSE_ATTEMPTS => {
                tokio::time::sleep(Duration::from_secs(1 << attempt)).await;
            }
            _ => break,
        }
    }
    tracing::warn!(child = %child, machine = %machine, "managed child snapshot not closed; will retry");
    Retirement::Pending
}

/// Whether a child's newest call ended long enough ago to retire it.
fn child_expired(record: &Record, now_ms: i64) -> bool {
    record.state.terminal()
        && now_ms.saturating_sub(record.finished_at_ms.unwrap_or(record.updated_at_ms))
            >= i64::try_from(CHILD_RETENTION.as_millis()).unwrap_or(i64::MAX)
}

/// Retire child conversations whose newest call finished before the
/// retention window, or whose parent is gone, one at a time so cleanup never
/// floods a Machine. Children still marked retiring are retried as well.
async fn reap_expired_children(state: &Arc<AppState>) {
    let Some(store) = state.store.clone() else {
        return;
    };
    let now = chrono::Utc::now().timestamp_millis();
    let mut closed = 0;
    let mut attempted = 0;
    for meta in state.hub.session_list() {
        if attempted >= CHILD_REAP_BATCH {
            break;
        }
        if matches!(
            meta.status,
            crate::core::Status::Busy | crate::core::Status::Starting
        ) {
            continue;
        }
        let Some((parent, _)) = child_location(&meta) else {
            continue;
        };
        let orphaned = state.hub.session_info(&parent).is_none();
        let retiring = state.managed_calls.retiring.lock().contains(&meta.id);
        if !retiring && !orphaned {
            // Cheap prefilter; retire_child rechecks under the fence.
            match store.managed_child(&parent, &meta.id).await {
                Ok(Some(record)) if child_expired(&record, now) => {}
                _ => continue,
            }
        }
        attempted += 1;
        let eligible = |record: &Record| orphaned || child_expired(record, now);
        if matches!(
            retire_child(state, &meta.id, eligible).await,
            Retirement::Closed
        ) {
            closed += 1;
        }
    }
    if attempted > 0 {
        tracing::info!(
            attempted,
            closed,
            "retired expired managed child conversations"
        );
    }
}

/// After a parent is deleted its calls are cancelled by their runners; once
/// they are terminal, its child conversations and snapshots are removed.
pub fn parent_deleted(state: &Arc<AppState>, parent: &str) {
    state.managed_calls.cleared_workers.forget(parent);
    let state = Arc::clone(state);
    let parent = parent.to_owned();
    tokio::spawn(async move {
        let Some(store) = state.store.clone() else {
            return;
        };
        for _ in 0..240 {
            let active = store.active_managed_calls().await.map(|records| {
                records
                    .iter()
                    .any(|record| record.placement.parent_session_id == parent)
            });
            if matches!(active, Ok(false)) {
                break;
            }
            tokio::time::sleep(Duration::from_secs(1)).await;
        }
        for meta in state.hub.session_list() {
            let Some(identity) = meta
                .execution_binding
                .as_ref()
                .and_then(crate::execution_environment::ExecutionBinding::managed_child)
            else {
                continue;
            };
            if identity.parent_session_id == parent {
                let _ = delete_child(&state, &meta.id);
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn record(state: &str, finished_at_ms: Option<i64>, updated_at_ms: i64) -> Record {
        serde_json::from_value(json!({
            "schema": 1, "call_id": "call-1", "request_id": "request-1",
            "request_digest": "sha256:00", "provider": "codex", "purpose": "analysis",
            "access": "read-only", "labels": {},
            "placement": {"service_id": "svc-1", "parent_session_id": "parent-1",
                "parent_revision": "sha256:00", "machine_id": "hawk",
                "workspace_id": "columbus", "cwd": "/tmp"},
            "child_session_id": "child-1", "state": state, "revision": 2,
            "created_at_ms": 0, "updated_at_ms": updated_at_ms, "started_at_ms": null,
            "finished_at_ms": finished_at_ms
        }))
        .unwrap()
    }

    #[test]
    fn only_children_finished_before_the_retention_window_expire() {
        let window = i64::try_from(CHILD_RETENTION.as_millis()).unwrap();
        let now = window * 2;
        assert!(child_expired(
            &record("completed", Some(now - window), now),
            now
        ));
        assert!(child_expired(
            &record("failed", None, now - window - 1),
            now
        ));
        // Still continuable inside the window.
        assert!(!child_expired(
            &record("completed", Some(now - window + 1), now),
            now
        ));
        // An active call keeps its child however old it is.
        assert!(!child_expired(&record("running", Some(0), 0), now));
    }

    #[test]
    fn a_native_slash_command_instruction_is_refused_before_start() {
        // sess-1795490077099: a continued Claude review sent
        // "/speckit.review-pr Round 3 ..."; the managed runtime ended its
        // process and the call failed as provider_error.
        for instruction in ["/speckit.review-pr Round 3", "  \n/compact", "/"] {
            assert!(native_command_instruction(instruction), "{instruction:?}");
        }
        for instruction in [
            "Follow the /speckit.review-pr workflow: round 3",
            "Review this round.",
            "path a/b",
        ] {
            assert!(!native_command_instruction(instruction), "{instruction:?}");
        }
        // The hint is fixed text: it never echoes the instruction.
        assert!(!NATIVE_COMMAND_HINT.contains("speckit"));
    }
}

mod admission_text;
pub use admission_text::*;
