//! Editable context and fresh-agent handoff. Preferences have no runtime side
//! effects; only an explicit, revision-fenced send can consume them.
use super::*;
use crate::core::SessionInfo;
use crate::session_context::{Context, Delivery, Injection, Link, NextAgent, Source};

mod cancel;
pub(super) mod fork;
mod inheritance;
pub mod lineage;
pub mod passing;
pub mod rollover;
pub mod settlement;
pub use cancel::cancel;
pub(crate) use cancel::is_cancellable_handoff_destination;
pub use fork::{duplicate, duplicate_options, fork, promote_btw};
pub use lineage::{
    get as lineage_get, history as lineage_history, question_page as lineage_question_page,
    question_pages as lineage_question_pages,
};

// Serializes short durable mutations and creation admission, including requests
// coming through MCP. A dropped HTTP request does not cancel the transaction.
type ContextLocks = std::collections::HashMap<String, std::sync::Weak<tokio::sync::Mutex<()>>>;
static WRITES: std::sync::LazyLock<parking_lot::Mutex<ContextLocks>> =
    std::sync::LazyLock::new(|| parking_lot::Mutex::new(ContextLocks::new()));

fn write_lock(id: &str) -> Arc<tokio::sync::Mutex<()>> {
    let mut locks = WRITES.lock();
    locks.retain(|_, lock| lock.strong_count() > 0);
    if let Some(lock) = locks.get(id).and_then(std::sync::Weak::upgrade) {
        return lock;
    }
    let lock = Arc::new(tokio::sync::Mutex::new(()));
    locks.insert(id.to_owned(), Arc::downgrade(&lock));
    lock
}

fn owned(state: &AppState, principal: &ProductPrincipal, id: &str) -> Result<SessionInfo, String> {
    state
        .hub
        .session_info(id)
        .filter(|info| {
            !info.meta.system
                && !info.meta.closing
                && !state.hub.is_managed_child(id)
                && (!state.product_auth_enabled
                    || info.meta.owner_user_id.as_deref() == Some(principal.user_id.as_str()))
        })
        .ok_or_else(|| "Session unavailable".into())
}

fn current_authority(state: &AppState, auth: &AuthenticatedProductRequest) -> Result<(), String> {
    if state.product_auth_enabled
        && !auth
            .permissions
            .as_ref()
            .is_some_and(|permissions| permissions.current(&state.hub, &auth.principal.username))
    {
        return Err("Permissions changed; reconnect before editing context".into());
    }
    Ok(())
}

async fn validate_sources_for_session(
    state: &AppState,
    principal: &ProductPrincipal,
    session_id: &str,
    ids: &[String],
) -> Result<(), String> {
    crate::session_context::validate_sources(ids)?;
    let mut missing = Vec::new();
    for id in ids {
        if owned(state, principal, id).is_err() {
            missing.push(id.as_str());
        }
    }
    if missing.is_empty() {
        return Ok(());
    }
    let hops = match state.store.as_ref() {
        Some(store) => store
            .child_display_lineage(session_id)
            .await
            .map(|l| l.hops)
            .unwrap_or_default(),
        None => Vec::new(),
    };
    for source in missing {
        let valid_archived = hops.iter().any(|edge| {
            edge.parent_session_id == source
                && (edge.owner_user_id.is_empty() || edge.owner_user_id == principal.user_id)
        });
        if !valid_archived {
            return Err("A linked session is no longer available".into());
        }
    }
    Ok(())
}

pub fn validate_sources(
    state: &AppState,
    principal: &ProductPrincipal,
    ids: &[String],
) -> Result<(), String> {
    crate::session_context::validate_sources(ids)?;
    for id in ids {
        owned(state, principal, id)?;
    }
    Ok(())
}

async fn capture_and_freeze(
    state: &AppState,
    principal: &ProductPrincipal,
    ids: &[String],
    parked_cutoffs: &std::collections::HashMap<String, u64>,
    child_session_id: Option<&str>,
) -> Result<(Vec<Source>, Vec<crate::core::LineageCaptureGuard>), String> {
    crate::session_context::validate_sources(ids)?;
    let auth_parent = child_session_id.and_then(|cid| state.hub.auth_parent(cid));
    let mut out = Vec::with_capacity(ids.len());
    let mut guards = Vec::with_capacity(ids.len());
    for source_id in ids {
        if let Some(&parked) = parked_cutoffs.get(source_id) {
            if state.hub.session_info(source_id).is_some() {
                owned(state, principal, source_id)?;
                let (before, guard) =
                    lineage::pin_and_freeze_source(state, source_id, Some(parked)).await?;
                guards.push(guard);
                out.push(Source {
                    session_id: source_id.clone(),
                    before,
                });
            } else if auth_parent.as_deref() == Some(source_id.as_str()) {
                // Archived lineage parent purged while waiting: keep exact parked cutoff.
                out.push(Source {
                    session_id: source_id.clone(),
                    before: parked,
                });
            } else {
                return Err("Session no longer exists".into());
            }
        } else {
            owned(state, principal, source_id)?;
            let (before, guard) = lineage::pin_and_freeze_source(state, source_id, None).await?;
            guards.push(guard);
            out.push(Source {
                session_id: source_id.clone(),
                before,
            });
        }
    }
    Ok((out, guards))
}

fn delivered_links(state: &AppState, sources: &[Source]) -> Vec<Link> {
    sources
        .iter()
        .map(|source| Link {
            session_id: source.session_id.clone(),
            before: source.before,
            title: state
                .hub
                .session_info(&source.session_id)
                .map(|info| info.meta.title)
                .unwrap_or_default(),
        })
        .collect()
}

async fn save(state: &AppState, id: &str, context: &Context) -> Result<(), String> {
    save_edit(state, id, context, None).await
}
async fn save_edit(
    state: &AppState,
    id: &str,
    context: &Context,
    fresh_owner: Option<&str>,
) -> Result<(), String> {
    let store = state.store.as_ref().ok_or("Context storage unavailable")?;
    let key = crate::session_context::key(id);
    let expected = state.hub.setting(&key);
    let value = serde_json::to_value(context).expect("context serializes");
    let stored = if let (Some(owner), Some(agent)) = (fresh_owner, &context.staged_agent) {
        if expected
            .as_ref()
            .and_then(|v| v["revision"].as_u64())
            .unwrap_or(0)
            .checked_add(1)
            != Some(context.revision)
        {
            return Err("Context changed; refresh before trying again".into());
        }
        store
            .stage_context_at_head(
                &key,
                expected.as_ref(),
                &value,
                owner,
                &agent.id,
                agent.revision,
            )
            .await
    } else {
        store
            .compare_and_put_setting(&key, expected.as_ref(), &value)
            .await
    };
    if !stored.map_err(|_| "Context storage unavailable")? {
        return Err("Context changed; refresh before trying again".into());
    }
    state.hub.load_settings(vec![(key, value)]);
    state.hub.context_state_changed(id);
    crate::session_context::announce(&state.hub, id, context);
    Ok(())
}

pub async fn initialize(
    state: &AppState,
    principal: &ProductPrincipal,
    id: &str,
    sources: Vec<String>,
    initial_cmid: Option<String>,
) -> Result<(), String> {
    initialize_with_prompt(state, principal, id, sources, initial_cmid, None).await
}

pub async fn initialize_with_prompt(
    state: &AppState,
    principal: &ProductPrincipal,
    id: &str,
    sources: Vec<String>,
    initial_cmid: Option<String>,
    initial_prompt: Option<&str>,
) -> Result<(), String> {
    if sources.is_empty() {
        return Ok(());
    }
    let (snapshots, _pin_guards) = capture_and_freeze(
        state,
        principal,
        &sources,
        &std::collections::HashMap::new(),
        Some(id),
    )
    .await?;
    let initial_is_command = initial_prompt.is_some_and(crate::session_context::is_command);
    if initial_cmid.is_some() && initial_is_command {
        // Do not bind linked context to a bootstrap slash command such as
        // `/compact`; park links in `waiting` so the first non-command message
        // claims them without blocking the initial command.
        let waiting = delivered_links(state, &snapshots);
        let context = Context {
            revision: 1,
            applied_revision: 1,
            waiting,
            ..Context::default()
        };
        return save(state, id, &context).await;
    }
    let captured_links = delivered_links(state, &snapshots);
    let (links, waiting) = if initial_cmid.is_some() {
        (captured_links, Vec::new())
    } else {
        // Park exact captured cutoffs in `waiting` so the first authored prompt
        // promotes them verbatim rather than recapturing a newer head later.
        (Vec::new(), captured_links)
    };
    let context = Context {
        revision: 1,
        applied_revision: 1,
        sources,
        delivery: initial_cmid.as_ref().map(|cmid| Delivery {
            operation: format!("create-{id}"),
            fingerprint: crate::admin::hex_sha256(cmid.as_bytes()),
            session_id: id.to_owned(),
            state: "preparing".into(),
            error: None,
            source_trashed: false,
            source_kept: None,
            returned: None,
        }),
        injection: initial_cmid.map(|cmid| Injection {
            cmid,
            sources: snapshots,
            follows_first_prompt: true,
        }),
        links,
        waiting,
        ..Context::default()
    };
    save(state, id, &context).await
}

/// Durably name the prompt that carries linked context before it reaches a
/// runtime. Without that record the prompt stays queued: links are never sent
/// on evidence that a restart could lose. Only one dispatch per session runs.
pub async fn claim_carrier(state: &AppState, id: &str, cmid: Option<&str>) -> Result<(), String> {
    claim_carrier_in(&state.hub, state.store.as_ref(), id, cmid).await
}

async fn claim_carrier_in(
    hub: &crate::core::Hub,
    store: Option<&crate::store::Store>,
    id: &str,
    cmid: Option<&str>,
) -> Result<(), String> {
    let unavailable = "Linked context could not be recorded; the message stays queued";
    if let Some(promoted) = crate::session_context::promotion(hub, id, cmid) {
        let store = store.ok_or(unavailable)?;
        let key = crate::session_context::key(id);
        let value = serde_json::to_value(&promoted).expect("context serializes");
        if !store
            .compare_and_put_setting(&key, hub.setting(&key).as_ref(), &value)
            .await
            .unwrap_or(false)
        {
            return Err(unavailable.into());
        }
        hub.load_settings(vec![(key, value)]);
        crate::session_context::announce(hub, id, &promoted);
    }
    let precomputed = match crate::session_context::carrier_claim_sources(hub, id, cmid) {
        Some(sources) => Some(
            crate::session_context::handoff_digest::build_preamble_async(hub, store, id, &sources)
                .await,
        ),
        None => None,
    };
    let Some((key, expected, value)) =
        crate::session_context::carrier_claim_with_preamble(hub, id, cmid, precomputed)
    else {
        return Ok(());
    };
    let store = store.ok_or(unavailable)?;
    let committed = match store
        .compare_and_put_setting(&key, expected.as_ref(), &value)
        .await
    {
        Ok(true) => true,
        // A lost reply may already have committed this exact record.
        _ => matches!(
            store
                .compare_and_put_setting(&key, Some(&value), &value)
                .await,
            Ok(true)
        ),
    };
    if committed {
        hub.load_settings(vec![(key, value)]);
        return Ok(());
    }
    // Refresh the stored record so the requeued prompt is decided on it.
    if let Ok(settings) = store.load_settings().await
        && let Some((key, stored)) = settings.into_iter().find(|(stored, _)| *stored == key)
    {
        hub.load_settings(vec![(key, stored)]);
    }
    Err(unavailable.into())
}

/// Publish the preference revision only after registration. An initial prompt
/// stays fenced until its ordinary submission has been admitted.
pub async fn initialized(state: &AppState, id: &str) -> Result<(), String> {
    let mut context = crate::session_context::read(&state.hub, id)?;
    if let Some(delivery) = &mut context.delivery
        && delivery.operation == format!("create-{id}")
        && delivery.state == "preparing"
    {
        delivery.state = "accepted".into();
        advance_applied(&mut context)?;
        save(state, id, &context).await?;
    } else if context.revision > 0 {
        crate::session_context::announce(&state.hub, id, &context);
    }
    Ok(())
}

fn view(
    state: &AppState,
    principal: &ProductPrincipal,
    id: &str,
) -> Result<serde_json::Value, String> {
    let resumed = owned(state, principal, id)?.meta.handoff_resumed;
    let context = crate::session_context::read(&state.hub, id)?;
    // A renewal's self-link is this session's own history, not a linked session.
    let links: Vec<_> = context.known_links().iter().filter(|link| link.session_id != id).map(|link| {
        match owned(state, principal, &link.session_id) {
            Ok(info) => serde_json::json!({"id":link.session_id,"available":true,"title":info.meta.title,"provider":info.meta.provider,"provider_account_id":info.meta.provider_account_id,"before":link.before}),
            Err(_) => serde_json::json!({"id":link.session_id,"available":false,"title":link.title,"before":link.before}),
        }
    }).collect();
    let sources: Vec<_> = context.sources.iter().map(|source| {
        match owned(state, principal, source) {
            Ok(info) => serde_json::json!({"id":source,"available":true,"title":info.meta.title,"provider":info.meta.provider,"provider_account_id":info.meta.provider_account_id,"workspace":info.meta.workspace_name}),
            Err(_) => serde_json::json!({"id":source,"available":false}),
        }
    }).collect();
    let mut delivery = context.delivery.clone();
    // A reserved intent is never an instruction to replay after a restart.
    if let Some(delivery) = &mut delivery {
        delivery.fingerprint.clear();
    }
    Ok(serde_json::json!({
        "revision":context.revision,"applied_revision":context.applied_revision,
        "sources":context.sources,"source_sessions":sources,"links":links,"pending_links":crate::session_context::pending_links(&context),"next_agent":context.next_agent,
        "staged_agent":context.staged_agent,
        "delivery":delivery,"injection_pending":context.injection.is_some(),"max_sources":crate::session_context::MAX_SOURCES,
        "handoff_resumed":resumed,
    }))
}

fn failure(error: String) -> Response {
    (
        StatusCode::CONFLICT,
        Json(serde_json::json!({"error":error})),
    )
        .into_response()
}

pub async fn get(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    match view(&state, &auth.principal, &id) {
        Ok(value) => Json(value).into_response(),
        Err(error) => failure(error),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Edit {
    revision: u64,
    sources: Vec<String>,
    #[serde(default)]
    next_agent: Option<serde_json::Value>,
    /// Explicit acknowledgement after inspecting an uncertain send. It clears
    /// only the pending preference; it never cancels or replays its destination.
    #[serde(default)]
    resolve_operation: Option<String>,
}

/// A fresh agent must not overtake the prompt that carries this session's own
/// context. The view exposes the injection so a form can wait on live status.
fn submitted_running(context: &Context, status: Status) -> bool {
    context.injection.is_some() && status == Status::Busy
}

/// Links wait for the next prompt without holding anything. Only a new agent
/// needs this session settled first.
fn editable(info: &SessionInfo, context: &Context, new_agent: bool) -> Result<(), String> {
    if context
        .delivery
        .as_ref()
        .is_some_and(|delivery| matches!(delivery.state.as_str(), "preparing" | "unknown"))
    {
        return Err("A send is unresolved. Check its destination before changing context; do not send it again.".into());
    }
    if new_agent && submitted_running(context, info.meta.status) {
        return Err("Wait for the submitted message to finish before changing context".into());
    }
    Ok(())
}

/// Save explicit option choices on a dormant destination; its first launch
/// replays them, like any Settings change on a sleeping session.
pub fn apply_overrides(
    state: &AppState,
    destination: &str,
    config: &serde_json::Map<String, serde_json::Value>,
    owner_authorized: bool,
) -> Result<(), String> {
    for (config_id, value) in config {
        state.hub.set_owner_config_preference(
            destination,
            config_id.clone(),
            value.clone(),
            owner_authorized,
        )?;
    }
    Ok(())
}

pub fn valid_overrides(
    config: &serde_json::Map<String, serde_json::Value>,
    owner_authorized: bool,
) -> Result<(), String> {
    if config.len() > 32 {
        return Err("Too many configuration choices".into());
    }
    for (config_id, value) in config {
        if config_id.is_empty()
            || config_id.len() > 128
            || crate::managed_config::is_internal_preference_key(config_id)
            || !matches!(
                value,
                serde_json::Value::String(_) | serde_json::Value::Bool(_)
            )
        {
            return Err(
                "Configuration choices must be option ids with a string or boolean value".into(),
            );
        }
        if config_id == crate::managed_config::CACHE_PROTECTION_ID
            && value == &serde_json::Value::Bool(true)
            && !owner_authorized
        {
            return Err(
                "enabling paid cache protection requires interactive owner authorization".into(),
            );
        }
    }
    Ok(())
}

fn paid_consent_key(id: &str) -> String {
    format!(
        "{}{id}",
        crate::core::settings_keys::SESSION_CONTEXT_PAID_CONSENT_PREFIX
    )
}

fn validate_target(target: &NextAgent, owner_authorized: bool) -> Result<(), String> {
    valid_overrides(&target.config, owner_authorized)?;
    for value in [&target.provider, &target.machine_id, &target.cwd] {
        if value.is_empty() || value.len() > 256 || value.contains('\0') {
            return Err("Choose a Provider and registered project".into());
        }
    }
    if target.machine_id == "local" || target.runtime_machine_id.as_deref() == Some("local") {
        return Err(
            "Fresh agents require an enrolled Machine and an isolated managed worktree".into(),
        );
    }
    if target
        .runtime_machine_id
        .as_ref()
        .is_some_and(|id| !crate::managed_calls::valid_id(id))
        || target
            .preset
            .as_ref()
            .is_some_and(|id| id.len() > 128 || id.contains('\0'))
    {
        return Err("Invalid agent selection".into());
    }
    Ok(())
}

enum SetError {
    Conflict(String),
    Denied(agents::Refusal),
}

impl From<String> for SetError {
    fn from(message: String) -> Self {
        Self::Conflict(message)
    }
}

impl From<&str> for SetError {
    fn from(message: &str) -> Self {
        Self::Conflict(message.to_owned())
    }
}

pub async fn set(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(edit): Json<Edit>,
) -> Response {
    let task = tokio::spawn(async move {
        let lock = write_lock(&id);
        let _guard = lock.lock().await;
        current_authority(&state, &auth)?;
        let info = owned(&state, &auth.principal, &id)?;
        let current = crate::session_context::read(&state.hub, &id)?;
        let mut check = current.clone();
        if let Some(operation) = &edit.resolve_operation {
            if !current
                .delivery
                .as_ref()
                .is_some_and(|delivery| &delivery.operation == operation)
                || !edit.sources.is_empty()
                || edit.next_agent.is_some()
            {
                return Err(
                    "Resolve only the exact inspected send, without submitting a replacement"
                        .into(),
                );
            }
            check.delivery = None;
        }
        let links_only = edit.next_agent.is_none();
        if edit.revision != current.revision {
            return Err("Context changed on another device; refresh before saving".into());
        }
        editable(&info, &check, !links_only)?;
        validate_sources(&state, &auth.principal, &edit.sources)?;
        let owner_authorized = matches!(auth.caller, crate::prompt_origin::RequestCaller::Person);
        session_api::placement::confirm_stage(&state, &auth, edit.next_agent.as_ref()).await?;
        let (next_agent, staged_agent) =
            agents::stage_target(&state, &auth, edit.next_agent).await?;
        if let Some(target) = &next_agent {
            validate_target(target, owner_authorized)?;
            provider_accounts::resolve_for_create(
                &state.accounts,
                &auth.principal.user_id,
                &target.provider,
                Some(&target.provider_account_id),
            )
            .await
            .map_err(str::to_owned)?;
            // A staged switch is a later person-started admission: only the
            // staging caller's own authority may pick an owner-started-only
            // Account, whichever way the target was named.
            agents::agent_initiated_allowed(
                &state.accounts,
                &auth.principal.user_id,
                &target.provider,
                &target.provider_account_id,
                agents::CallerKind::of(&auth),
            )
            .await
            .map_err(SetError::Denied)?;
        } else if edit.sources.contains(&id) {
            return Err("Linking this session to itself requires a fresh agent".into());
        }
        let revision = current
            .revision
            .checked_add(1)
            .ok_or("Context revision exhausted")?;
        let links = current.known_links();
        // Staging a new agent leaves the waiting links in place: going back
        // must not move their point. Hold source pins until after `save` commits.
        let mut _pin_guards = Vec::new();
        let waiting = if links_only {
            let (captured, guards) = capture_and_freeze(
                &state,
                &auth.principal,
                &edit.sources,
                &std::collections::HashMap::new(),
                Some(&id),
            )
            .await?;
            _pin_guards = guards;
            let links = delivered_links(&state, &captured);
            links
                .into_iter()
                .map(|link| {
                    current
                        .waiting
                        .iter()
                        .find(|known| known.session_id == link.session_id)
                        .cloned()
                        .unwrap_or(link)
                })
                .collect()
        } else {
            current.waiting.clone()
        };
        let delivery = current
            .delivery
            .filter(|delivery| matches!(delivery.state.as_str(), "accepted" | "failed"));
        let saved = Context {
            revision,
            applied_revision: if links_only {
                revision
            } else {
                current.applied_revision
            },
            sources: if links_only { Vec::new() } else { edit.sources },
            next_agent,
            staged_agent,
            delivery,
            // A claimed injection may still be retried by its prompt.
            injection: current.injection,
            links,
            waiting,
            workspace_base: current.workspace_base,
            workspace_include_uncommitted: current.workspace_include_uncommitted,
            rollover: current.rollover,
            carried_queue_ids: current.carried_queue_ids,
        };
        current_authority(&state, &auth)?;
        owned(&state, &auth.principal, &id)?;
        let _queue_guard = state.hub.begin_context_edit(&id, links_only)?;
        let consent_value = if saved.next_agent.is_some() && owner_authorized {
            serde_json::json!(saved.revision)
        } else {
            serde_json::Value::Null
        };
        // Every newly staged selection must still be current, including
        // sessions.context_set. Continuations replay via save() instead.
        save_edit(&state, &id, &saved, Some(&auth.principal.user_id)).await?;
        state.hub.set_setting(paid_consent_key(&id), consent_value);
        Ok::<serde_json::Value, SetError>(view(&state, &auth.principal, &id)?)
    })
    .await;
    match task {
        Ok(Ok(value)) => Json(value).into_response(),
        Ok(Err(SetError::Denied(refusal))) => {
            (StatusCode::FORBIDDEN, Json(refusal.body())).into_response()
        }
        Ok(Err(SetError::Conflict(error))) => failure(error),
        Err(_) => failure("Context save outcome is unknown; refresh before retrying".into()),
    }
}

#[derive(Deserialize, Serialize)]
#[serde(deny_unknown_fields)]
pub struct Send {
    revision: u64,
    operation: String,
    #[serde(default)]
    text: String,
    #[serde(default)]
    content: Vec<serde_json::Value>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    consume_queued_id: Option<String>,
}

fn fingerprint(request: &Send) -> String {
    crate::admin::hex_sha256(&serde_json::to_vec(request).expect("send serializes"))
}

fn replay(context: &Context, request: &Send) -> Result<Option<Delivery>, String> {
    if let Some(previous) = &context.delivery {
        if previous.operation == request.operation {
            if previous.fingerprint != fingerprint(request) {
                return Err("This send id already names another message".into());
            }
            return Ok(Some(previous.clone()));
        }
        if matches!(previous.state.as_str(), "preparing" | "unknown") {
            return Err(
                "The previous send is unresolved; inspect its receipt before sending again".into(),
            );
        }
    }
    Ok(None)
}

fn advance_applied(context: &mut Context) -> Result<(), String> {
    context.revision = context
        .revision
        .checked_add(1)
        .ok_or("Context revision exhausted")?;
    context.applied_revision = context.revision;
    Ok(())
}

async fn creation_error(response: Response) -> String {
    let status = response.status();
    let fallback = format!("Session creation refused (HTTP {})", status.as_u16());
    let Ok(bytes) = axum::body::to_bytes(response.into_body(), 4096).await else {
        return fallback;
    };
    if let Ok(value) = serde_json::from_slice::<serde_json::Value>(&bytes) {
        return value
            .get("error")
            .and_then(|error| error.as_str().or_else(|| error.get("code")?.as_str()))
            .filter(|text| !text.trim().is_empty())
            .map_or(fallback, str::to_owned);
    }
    String::from_utf8(bytes.to_vec())
        .ok()
        .filter(|text| !text.trim().is_empty())
        .unwrap_or(fallback)
}

/// A continuation in the source's project on its Machine picks up the work
/// where it stands: a new worktree holding the source's commits and uncommitted
/// changes. The source's own worktree stays intact for Undo and Restore.
/// A finalized colocated binding already attests a prepared worktree, even
/// when the source has no resumable native conversation (e.g. after Clear).
fn workspace_base(
    state: &AppState,
    source: &crate::core::SessionMeta,
    target: &NextAgent,
) -> Result<Option<String>, String> {
    let Ok((machine_id, _, project)) = fork::placement(source) else {
        return Ok(None);
    };
    let colocated = source
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.colocated());
    if colocated
        .as_ref()
        .is_some_and(|binding| !binding.mode.is_worktree())
        || (colocated.is_none()
            && source.workspace_source_path.as_deref() == Some(source.cwd.as_str()))
    {
        return Ok(None);
    }
    let has_workspace =
        state.hub.agent_session_id_for_resume(&source.id).is_some() || colocated.is_some();
    if machine_id != target.machine_id || project != target.cwd || !has_workspace {
        return Ok(None);
    }
    let required_protocol = fork::workspace_fork_protocol(target);
    if state
        .machine_control
        .machine_supports(&machine_id, required_protocol)
    {
        return Ok(Some(source.id.clone()));
    }
    // An automatic handoff on a colocated target must not silently discard
    // the source's work just because the target cannot prepare that fork.
    if required_protocol == crate::machine_protocol::COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION {
        return Err(format!(
            "Machine {machine_id} must be updated before it can prepare a forked colocated workspace"
        ));
    }
    Ok(None)
}

async fn prepare_target(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    context: &Context,
    delivery: &Delivery,
) -> Result<Option<String>, String> {
    crate::server::agents::policy::check(state, id).await?;
    let target_id = &delivery.session_id;
    let workspace_base = if let Some(target) = &context.next_agent {
        let staged_owner_consent = state
            .hub
            .setting(&paid_consent_key(id))
            .and_then(|value| value.as_u64())
            == Some(context.revision);
        validate_target(target, staged_owner_consent)?;
        let source = owned(state, &auth.principal, id)?.meta;
        inheritance::preflight(state, auth, &source, target).await?;
        let workspace_base = workspace_base(state, &source, target)?;
        let actor = folder_actor(state, &auth.principal);
        state.hub.continuation_folder(id, &actor)?;
        save(
            state,
            target_id,
            &Context {
                revision: 1,
                sources: context.sources.clone(),
                delivery: Some(delivery.clone()),
                workspace_base: workspace_base.clone(),
                ..Context::default()
            },
        )
        .await?;
        let create = NewSessionRequest {
            agent_id: context.staged_agent.as_ref().map(|a| a.id.clone()),
            agent_revision: context.staged_agent.as_ref().map(|a| a.revision),
            overrides: context
                .staged_agent
                .as_ref()
                .map(|a| a.overrides.clone())
                .unwrap_or_default(),
            binding: agents::staged_binding(
                state,
                &auth.principal.user_id,
                context.staged_agent.as_ref(),
            )
            .await?,
            provider: target.provider.clone(),
            provider_account_id: Some(target.provider_account_id.clone()),
            machine_id: target.machine_id.clone(),
            runtime_machine_id: target.runtime_machine_id.clone(),
            cwd: Some(target.cwd.clone()),
            preset: target.preset.clone(),
            sol_delegation: None,
            defer_sol_delegation_snapshot: false,
            folder_id: None,
            system: false,
            origin: SessionOrigin::Web,
            initial_prompt: None,
            context_sources: vec![],
            reserved_id: Some(target_id.clone()),
            retained_auth_generation: None,
        };
        let response = crate::server::agents::policy::CONTINUATION
            .scope(
                id.to_owned(),
                api_new_session(State(state.clone()), Extension(auth.clone()), Json(create)),
            )
            .await;
        if !response.status().is_success() {
            return Err(creation_error(response).await);
        }
        current_authority(state, auth)?;
        let source = owned(state, &auth.principal, id)?.meta;
        let destination = owned(state, &auth.principal, target_id)?.meta;
        if target.inherit_settings {
            inheritance::apply(state, &source, &destination, target)?;
        }
        let staged_owner_consent = state
            .hub
            .setting(&paid_consent_key(id))
            .and_then(|value| value.as_u64())
            == Some(context.revision);
        apply_overrides(state, target_id, &target.config, staged_owner_consent)?;
        state
            .hub
            .place_continuation(id, target_id, target.inherit_settings, &actor)?;
        workspace_base
    } else {
        None
    };
    current_authority(state, auth)?;
    owned(state, &auth.principal, id)?;
    let admitted = crate::session_context::read(&state.hub, id)?;
    if admitted.revision != context.revision
        || !admitted
            .delivery
            .as_ref()
            .is_some_and(|previous| previous.operation == delivery.operation)
    {
        return Err("The pending handoff changed during preparation; inspect its destination before retrying".into());
    }
    validate_sources_for_session(state, &auth.principal, id, &context.sources).await?;
    owned(state, &auth.principal, target_id)?;
    crate::server::agents::policy::check(state, target_id).await?;
    Ok(workspace_base)
}

/// No prompt has been submitted on this path. Preserve that definite outcome
/// and release any dormant destination's fence. Failed persistence remains
/// observation-only; never guess that a post-dispatch error means failure.
async fn preparation_failed(
    state: &AppState,
    id: &str,
    context: &mut Context,
    delivery: &mut Delivery,
    error: String,
) -> Result<(), String> {
    delivery.state = "failed".into();
    delivery.error = Some(
        if delivery.session_id != id && state.hub.session_info(&delivery.session_id).is_some() {
            format!(
                "{error} A destination was created but no message was sent. Inspect or delete that session before retrying."
            )
        } else {
            error
        },
    );
    if delivery.session_id != id
        && state
            .hub
            .setting(&crate::session_context::key(&delivery.session_id))
            .is_some()
    {
        let mut target = crate::session_context::read(&state.hub, &delivery.session_id)?;
        advance_applied(&mut target)?;
        target.sources.clear();
        target.next_agent = None;
        target.staged_agent = None;
        target.injection = None;
        target.delivery = Some(delivery.clone());
        save(state, &delivery.session_id, &target).await?;
    }
    context.revision = context
        .revision
        .checked_add(1)
        .ok_or("Context revision exhausted")?;
    context.delivery = Some(delivery.clone());
    save(state, id, context).await
}

fn continuation_blocked(in_flight: bool, status: Status) -> bool {
    in_flight || matches!(status, Status::Busy | Status::Starting)
}

#[allow(clippy::type_complexity)]
fn resolve_send_payload(
    state: &AppState,
    id: &str,
    context: &Context,
    request: &Send,
) -> Result<
    (
        String,
        Vec<serde_json::Value>,
        Vec<serde_json::Value>,
        Option<crate::core::session_continuation::AdmittedQueuedConsume>,
    ),
    String,
> {
    if !crate::managed_calls::valid_id(&request.operation) {
        return Err("A nonempty message and a stable operation id are required".into());
    }
    let (text, content, admitted_consumed) = if let Some(qid) = request.consume_queued_id.as_deref()
    {
        if context.next_agent.is_none() {
            return Err("Consuming a queued message requires a fresh agent".into());
        }
        let row = state
            .hub
            .queued_message(id, qid)
            .ok_or_else(|| "That queued message is no longer in the queue".to_owned())?;
        let admitted = crate::core::session_continuation::AdmittedQueuedConsume {
            id: row.id.clone(),
            text: row.text.clone(),
            content: row.content.clone(),
        };
        if request.text.trim().is_empty() && request.content.is_empty() {
            (row.text, row.content, Some(admitted))
        } else {
            let row_blocks = build_prompt_blocks(&row.text, &row.content);
            let req_blocks = build_prompt_blocks(&request.text, &request.content);
            let same = match (row_blocks, req_blocks) {
                (Some(a), Some(b)) => {
                    serde_json::to_value(&a).ok() == serde_json::to_value(&b).ok()
                }
                _ => false,
            };
            if !same {
                return Err(
                    "That queued message changed before sending; refresh and try again".into(),
                );
            }
            (
                request.text.clone(),
                request.content.clone(),
                Some(admitted),
            )
        }
    } else {
        (request.text.clone(), request.content.clone(), None)
    };
    let Some(built_blocks) = build_prompt_blocks(&text, &content) else {
        return Err("A nonempty message and a stable operation id are required".into());
    };
    let json_blocks: Vec<serde_json::Value> = built_blocks
        .iter()
        .map(|b| serde_json::to_value(b).unwrap_or_default())
        .collect();
    if context.next_agent.is_some() && crate::session_context::is_command_blocks(&json_blocks) {
        return Err("A command needs a conversation, so it cannot start the new agent. Write its first message, or go Back to run this here.".into());
    }
    if crate::wrap_up::is_compaction_prompt_blocks(&json_blocks) {
        return Err("Compaction cannot carry pending context changes; send a normal message or cancel pending context changes.".into());
    }
    Ok((text, content, json_blocks, admitted_consumed))
}

async fn lock_pending_pair(
    hub: &crate::core::Hub,
    a: &str,
    b: &str,
) -> (
    tokio::sync::OwnedMutexGuard<()>,
    tokio::sync::OwnedMutexGuard<()>,
) {
    if a <= b {
        let first = hub.pending_commit_lock(a).await;
        let second = hub.pending_commit_lock(b).await;
        (first, second)
    } else {
        let first = hub.pending_commit_lock(b).await;
        let second = hub.pending_commit_lock(a).await;
        (first, second)
    }
}

const PENDING_TRANSFER_MAX_ATTEMPTS: usize = 16;
const PENDING_TRANSFER_RETRY_BASE_MS: u64 = 15;

async fn transfer_pending_durably(
    state: &Arc<AppState>,
    source: &str,
    destination: &str,
    admitted_consumed: Option<&crate::core::session_continuation::AdmittedQueuedConsume>,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<Vec<String>, String> {
    use crate::core::session_continuation::PendingTransferBegin;
    for attempt in 0..PENDING_TRANSFER_MAX_ATTEMPTS {
        let _locks = lock_pending_pair(&state.hub, source, destination).await;
        lineage::flush_store_barrier(state, &[source, destination]).await?;
        let plan = match state.hub.begin_transfer_pending_on_replace(
            source,
            destination,
            admitted_consumed,
            caller,
        ) {
            PendingTransferBegin::Prepared(plan) => *plan,
            PendingTransferBegin::NoChanges => return Ok(Vec::new()),
            PendingTransferBegin::Ineligible => {
                return Err(
                    "Could not transfer drafts and queue: session is no longer eligible".into(),
                );
            }
            PendingTransferBegin::Contended => {
                drop(_locks);
                if attempt + 1 < PENDING_TRANSFER_MAX_ATTEMPTS {
                    let delay = PENDING_TRANSFER_RETRY_BASE_MS * (attempt as u64 + 1).min(8);
                    tokio::time::sleep(std::time::Duration::from_millis(delay)).await;
                    continue;
                }
                return Err(
                    "Pending draft or queue commit is still in progress; retry replacing this session"
                        .into(),
                );
            }
        };
        if let Some(store) = state.store.as_ref() {
            store
                .transfer_session_pending_atomic(
                    &plan.from,
                    &plan.from_durable_queue,
                    &plan.from_drafts,
                    &plan.to,
                    &plan.to_durable_queue,
                    &plan.to_drafts,
                )
                .await
                .map_err(|error| format!("Could not transfer drafts and queue ({error})"))?;
        }
        let carried = plan.carried_queue_ids.clone();
        let needs_flush = state.hub.commit_transfer_pending_memory(plan);
        if needs_flush {
            lineage::flush_store_barrier(state, &[source, destination]).await?;
        }
        return Ok(carried);
    }
    Err("Pending draft or queue commit is still in progress; retry replacing this session".into())
}

async fn deliver(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: String,
    request: Send,
) -> Result<Delivery, String> {
    let lock = write_lock(&id);
    let _guard = lock.lock().await;
    current_authority(&state, &auth)?;
    let mut info = owned(&state, &auth.principal, &id)?;
    let mut context = crate::session_context::read(&state.hub, &id)?;
    if let Some(previous) = replay(&context, &request)? {
        return Ok(previous);
    }
    let (text, content, _json_blocks, admitted_consumed) =
        resolve_send_payload(&state, &id, &context, &request)?;
    // Sending names its own carrier, for callers that want a receipt.
    let links_waiting = context.next_agent.is_none() && !context.waiting.is_empty();
    if request.revision != context.revision
        || (context.applied_revision == context.revision && !links_waiting)
    {
        return Err("Context changed or was already applied; refresh before sending".into());
    }
    let mut parked_cutoffs = std::collections::HashMap::new();
    if links_waiting {
        for link in &context.waiting {
            parked_cutoffs.insert(link.session_id.clone(), link.before);
        }
        context.sources = crate::session_context::pending_links(&context);
        context.waiting.clear();
    }
    if context.next_agent.is_some() {
        // The rows would be drafts of a session that nothing pauses.
        if state.hub.needs_person(&id, &auth.caller) {
            return Err(crate::core::PAUSE_NEEDS_A_PERSON.into());
        }
        if continuation_blocked(
            state.hub.session_has_in_flight_prompt(&id),
            info.meta.status,
        ) {
            return Err(
                "Wait for this agent to finish, or stop it before starting the new agent".into(),
            );
        }
        if state.hub.is_actor_session(&id) {
            // Its queue goes to the new session, which is the Hub's.
            let returns = state.session_maintenance.returns.get();
            let returns = returns.ok_or(crate::core::ACTOR_REFUSAL)?;
            returns.bring_back(&state, &id).await?;
            info = owned(&state, &auth.principal, &id)?;
        }
    } else if info.queue_count > 0 {
        return Err("Wait for this agent to finish, or stop it and resolve its queue before starting the new context".into());
    }
    let (sources, _pin_guards) = capture_and_freeze(
        &state,
        &auth.principal,
        &context.sources,
        &parked_cutoffs,
        Some(&id),
    )
    .await?;
    let target_id = if context.next_agent.is_some() {
        state.supervisor.reserve_session_id()
    } else {
        id.clone()
    };
    let target_lock = (target_id != id).then(|| write_lock(&target_id));
    let _target_guard = match target_lock.as_ref() {
        Some(lock) => Some(lock.lock().await),
        None => None,
    };
    let mut delivery = Delivery {
        operation: request.operation.clone(),
        fingerprint: fingerprint(&request),
        session_id: target_id.clone(),
        state: "preparing".into(),
        ..Delivery::default()
    };
    context.delivery = Some(delivery.clone());
    save(&state, &id, &context).await?;

    let workspace_base = match prepare_target(&state, &auth, &id, &context, &delivery).await {
        Ok(base) => base,
        Err(error) => {
            preparation_failed(&state, &id, &mut context, &mut delivery, error).await?;
            return Ok(delivery);
        }
    };
    let cmid = format!("context-{}", request.operation);
    let mut target_context = if target_id == id {
        context.clone()
    } else {
        Context {
            revision: 1,
            sources: context.sources.clone(),
            delivery: Some(delivery.clone()),
            // Keep the plan used for registration, even if the Machine
            // reconnects between admitting and dispatching this handoff.
            workspace_base,
            ..Context::default()
        }
    };
    advance_applied(&mut target_context)?;
    target_context.next_agent = None;
    target_context.staged_agent = None;
    let links = delivered_links(&state, &sources);
    target_context.injection = Some(Injection {
        cmid: cmid.clone(),
        sources,
        follows_first_prompt: true,
    });
    if let Err(error) = save(&state, &target_id, &target_context).await {
        preparation_failed(&state, &id, &mut context, &mut delivery, error).await?;
        return Ok(delivery);
    }
    if target_id != id
        && let Err(error) =
            lineage::record_replace_edge(&state, &target_id, &info.meta, &target_context).await
    {
        preparation_failed(&state, &id, &mut context, &mut delivery, error).await?;
        return Ok(delivery);
    }
    dispatch_prepared_context(
        &state,
        &auth.caller,
        &id,
        &target_id,
        context,
        target_context,
        links,
        delivery,
        text,
        content,
        admitted_consumed,
        cmid,
    )
    .await
}

/// The message goes first, as in the Hub. The error is why the actor did not take
/// it, or `None` if nobody knows.
async fn give_to_actor(
    state: &Arc<AppState>,
    caller: &crate::prompt_origin::RequestCaller,
    id: &str,
    prompt: (String, Vec<serde_json::Value>),
    cmid: String,
) -> Result<(), Option<&'static str>> {
    use super::client_commands::actor::{Admission, Place, submit};
    match submit(state, caller, id, prompt, Some(cmid), Place::Next).await {
        Admission::Accepted | Admission::Repeated => Ok(()),
        Admission::Refused(reason) => Err(Some(reason)),
        Admission::NotStored => Err(Some(super::actor_commands::NOT_STORED)),
        Admission::Unknown => Err(None),
    }
}

#[allow(clippy::too_many_arguments)]
async fn dispatch_prepared_context(
    state: &Arc<AppState>,
    caller: &crate::prompt_origin::RequestCaller,
    id: &str,
    target_id: &str,
    mut context: Context,
    target_context: Context,
    links: Vec<Link>,
    mut delivery: Delivery,
    text: String,
    content: Vec<serde_json::Value>,
    admitted_consumed: Option<crate::core::session_continuation::AdmittedQueuedConsume>,
    cmid: String,
) -> Result<Delivery, String> {
    // No retry ever reaches this dispatch twice: the durable intent above is
    // observation-only, even if the process dies before recording acceptance.
    let admission = if state.hub.is_actor_session(target_id) {
        give_to_actor(state, caller, target_id, (text, content), cmid).await
    } else {
        let admission = state
            .hub
            .submit_context(target_id, text, content, cmid, caller);
        let refused = "The prompt was not admitted; retry with a new send id";
        admission.admitted().then_some(()).ok_or(Some(refused))
    };
    match admission {
        Ok(()) => {}
        Err(Some(refused)) => {
            let refused = refused.to_owned();
            preparation_failed(state, id, &mut context, &mut delivery, refused).await?;
            return Ok(delivery);
        }
        Err(None) => {
            // Only this message may leave, if it was stored, until a person has
            // looked at the receipt.
            delivery.state = "unknown".into();
            delivery.error = Some(super::actor_commands::UNKNOWN.into());
            let mut unknown = target_context;
            unknown.delivery = Some(delivery.clone());
            save(state, id, &unknown).await?;
            return Ok(delivery);
        }
    }
    finalize_delivery_contexts(
        state,
        caller,
        id,
        target_id,
        context,
        target_context,
        links,
        delivery,
        admitted_consumed.as_ref(),
    )
    .await
}

#[allow(clippy::too_many_arguments)]
async fn finalize_delivery_contexts(
    state: &Arc<AppState>,
    caller: &crate::prompt_origin::RequestCaller,
    id: &str,
    target_id: &str,
    mut context: Context,
    mut target_context: Context,
    links: Vec<Link>,
    mut delivery: Delivery,
    admitted_consumed: Option<&crate::core::session_continuation::AdmittedQueuedConsume>,
) -> Result<Delivery, String> {
    delivery.state = "accepted".into();
    target_context.remember_links(links);
    if target_id != id {
        // Atomically persist transferred drafts & remaining user queue rows to
        // SQL BEFORE recording `accepted` or lifting source's dispatch fence.
        target_context.carried_queue_ids =
            transfer_pending_durably(state, id, target_id, admitted_consumed, caller).await?;
        target_context.delivery = Some(delivery.clone());
        save(state, target_id, &target_context).await?;
    }
    if target_id == id {
        context = target_context;
    } else {
        advance_applied(&mut context)?;
    }
    context.applied_revision = context.revision;
    context.next_agent = None;
    context.staged_agent = None;
    if target_id != id {
        context.sources.clear();
        context.waiting.clear();
    }
    if target_id != id {
        delivery.source_kept = Some(settlement::MOVING.to_owned());
    }
    context.delivery = Some(delivery.clone());
    save(state, id, &context).await?;
    if target_id != id {
        retire_source(state, id, &mut context, &mut delivery).await;
    }
    Ok(delivery)
}

/// The work moved on, so the original leaves the list and stops holding a
/// Machine slot. It stays readable until Trash retention ends. Work that
/// still has to move or end keeps it as read-only history beside the
/// continuation, with the reason recorded for its dock; the settlement
/// retires it once nothing is left. The caller holds the write lock.
async fn retire_source(
    state: &Arc<AppState>,
    id: &str,
    context: &mut Context,
    delivery: &mut Delivery,
) {
    // A new handoff returns a source the user had kept working in to history.
    state.hub.set_handoff_resumed(id, false);
    state.hub.refresh_handoffs(Some(id));
    settlement::settle_promptly(state, id).await;
    if let Ok(settled) = crate::session_context::read(&state.hub, id)
        && let Some(receipt) = settled.delivery.clone()
    {
        *delivery = receipt;
        *context = settled;
    }
}

pub async fn send(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(request): Json<Send>,
) -> Response {
    let response_state = state.clone();
    match tokio::spawn(deliver(state, auth, id, request)).await {
        Ok(Ok(mut receipt)) => {
            receipt.fingerprint.clear();
            let session = response_state
                .hub
                .session_info(&receipt.session_id)
                .map(|info| info.meta.for_client());
            let mut value = serde_json::to_value(receipt).expect("receipt serializes");
            value["session"] = serde_json::to_value(session).expect("session serializes");
            (StatusCode::ACCEPTED, Json(value)).into_response()
        }
        Ok(Err(error)) => failure(error),
        Err(_) => {
            failure("Send outcome is unknown; inspect session context before retrying".into())
        }
    }
}

/// Keep working in a handed-off source beside its continuation. This is the
/// user's explicit choice of two lines of work; the Web stops showing the
/// source as read-only history. A later handoff from it clears the choice.
pub async fn continue_here(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
) -> Response {
    if let Err(reason) = crate::server::agents::policy::check(&state, &id).await {
        return failure(reason);
    }
    // Excludes the settlement: work either moved before this or stays here.
    let lock = write_lock(&id);
    let _guard = lock.lock().await;
    let result = current_authority(&state, &auth)
        .and_then(|()| owned(&state, &auth.principal, &id))
        .and_then(|_| {
            if state
                .hub
                .session_list()
                .iter()
                .any(|meta| meta.continued_from.as_deref() == Some(id.as_str()))
            {
                state.hub.set_handoff_resumed(&id, true);
                Ok(())
            } else {
                Err("No session continues this one".to_owned())
            }
        });
    if result.is_ok() {
        // What it says is not lost: the settlement goes on with it.
        passing::follow(&state, &id).await;
    }
    match result {
        Ok(()) => Json(serde_json::json!({
            "session": state.hub.session_info(&id).map(|info| info.meta.for_client()),
        }))
        .into_response(),
        Err(error) => failure(error),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn prepared_context_refused_by_trash_records_failure_not_acceptance() {
        let fixture = super::super::peer_notices::tests::document_fixture().await;
        let state = &fixture.state;
        let id = "context-trash";
        fixture.add(id, "codex", false).await;
        state.hub.set_status(id, Status::Exited, None);
        let request = Send {
            revision: 1,
            operation: "ctx-race".into(),
            text: "keep".into(),
            content: vec![],
            consume_queued_id: None,
        };
        let delivery = Delivery {
            operation: request.operation.clone(),
            fingerprint: fingerprint(&request),
            session_id: id.into(),
            state: "preparing".into(),
            ..Default::default()
        };
        let context = Context {
            revision: 1,
            delivery: Some(delivery.clone()),
            ..Default::default()
        };
        save(state, id, &context).await.unwrap();
        let reservation = state
            .hub
            .reserve_trash_items(
                &crate::session_folders::FolderActor::local(),
                &[],
                &[id.into()],
                1,
            )
            .unwrap();
        let receipt = dispatch_prepared_context(
            state,
            &crate::prompt_origin::RequestCaller::Person,
            id,
            id,
            context.clone(),
            context,
            vec![],
            delivery,
            request.text,
            request.content,
            None,
            "context-ctx-race".into(),
        )
        .await
        .unwrap();
        assert_eq!(receipt.state, "failed");
        assert!(
            state
                .hub
                .queue_and_drafts(id, |_| true)
                .unwrap()
                .0
                .is_empty()
        );
        assert_eq!(
            crate::session_context::read(&state.hub, id)
                .unwrap()
                .delivery
                .unwrap()
                .state,
            "failed"
        );
        drop(reservation);
    }

    // Exercise the real admission, carrier claim and dispatch-provenance
    // boundaries shared by Replace, Linked Fork and native Fork. No provider
    // process is required to replay the resulting worker content blocks.
    #[tokio::test]
    async fn first_handoff_and_fork_prompts_keep_owner_dispatch_and_attachments() {
        use crate::prompt_origin::{DeliveryOrigin, RequestCaller};
        use serde_json::json;

        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let hub = &state.hub;
        let store = state.store.as_ref().unwrap();
        fixture.add("echo-source", "codex", false).await;
        let (tx, mut rx) = tokio::sync::mpsc::channel(16);
        hub.set_dispatch_tx(tx);
        let content = vec![
            json!({"type":"image","mimeType":"image/png","data":"AQID"}),
            json!({"type":"text","text":"first question"}),
            json!({"type":"image","mimeType":"image/png","data":"BAUG"}),
            json!({"type":"text","text":"second question"}),
        ];
        for provider in ["claude-code", "codex", "antigravity"] {
            for split in [false, true] {
                for mode in ["replace", "linked", "fork", "fork-from-turn"] {
                    if mode.starts_with("fork") && provider == "antigravity" {
                        continue; // Antigravity has Linked Fork, not native ACP fork.
                    }
                    let id = format!("{provider}-{split}-{mode}");
                    let cmid = format!("context-{id}");
                    let meta = fixture.add(&id, provider, split).await;
                    assert_eq!(meta.execution_binding.is_some(), split);
                    hub.set_status(&id, Status::Exited, None);
                    stage_first_echo_destination(state, &id, &cmid, mode).await;
                    if mode == "replace" {
                        hub.submit_context(
                            &id,
                            String::new(),
                            content.clone(),
                            cmid.clone(),
                            &RequestCaller::Person,
                        );
                    } else {
                        hub.submit(
                            &id,
                            String::new(),
                            content.clone(),
                            Some(cmid.clone()),
                            &RequestCaller::Person,
                        );
                    }
                    let req = rx.try_recv().expect("one admitted first prompt");
                    assert_eq!(req.session_id, id);
                    assert_eq!(req.cmid.as_deref(), Some(cmid.as_str()));
                    assert_eq!(req.dispatch_origin, DeliveryOrigin::Owner);
                    assert_eq!(req.trigger, DeliveryOrigin::Owner);
                    claim_carrier(state, &id, req.cmid.as_deref())
                        .await
                        .unwrap();
                    let (dispatched_cmid, _) =
                        super::super::background_jobs::record_dispatch_provenance_in(
                            hub,
                            Some(store),
                            &id,
                            req.cmid.clone(),
                            req.dispatch_origin.clone(),
                            req.trigger.clone(),
                        )
                        .await
                        .unwrap();
                    assert_eq!(dispatched_cmid, cmid);
                    assert_eq!(
                        store
                            .prompt_dispatch(&id, &cmid)
                            .await
                            .unwrap()
                            .unwrap()
                            .origin,
                        DeliveryOrigin::Owner
                    );
                    let blocks = crate::session_context::prompt_content(
                        hub,
                        &id,
                        Some(&cmid),
                        build_prompt_blocks(&req.text, &req.content).unwrap(),
                    )
                    .unwrap();
                    let context_carrier = matches!(mode, "replace" | "linked");
                    assert_eq!(blocks.len(), content.len() + usize::from(context_carrier));
                    if context_carrier {
                        assert!(crate::prompt_origin::is_linked_session_preamble(&blocks[0]));
                    }
                    assert_eq!(&blocks[usize::from(context_carrier)..], content);
                    assert_first_echo_projection(hub, &id, &cmid, provider, &blocks);
                    assert!(rx.try_recv().is_err(), "no second dispatch");
                }
            }
        }
    }

    async fn stage_first_echo_destination(state: &AppState, id: &str, cmid: &str, mode: &str) {
        let hub = &state.hub;
        match mode {
            "replace" => {
                hub.set_continued_from(id, Some("echo-source".into()));
                // The exact context installed by deliver() before
                // admitting the bootstrap via submit_context.
                save(
                    state,
                    id,
                    &Context {
                        revision: 2,
                        applied_revision: 2,
                        delivery: Some(Delivery {
                            operation: id.to_owned(),
                            session_id: id.to_owned(),
                            state: "preparing".into(),
                            ..Default::default()
                        }),
                        injection: Some(Injection {
                            cmid: cmid.to_owned(),
                            follows_first_prompt: true,
                            sources: vec![Source {
                                session_id: "echo-source".into(),
                                before: 1,
                            }],
                        }),
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            }
            "linked" => {
                hub.set_forked_from(id, Some("echo-source".into()));
                // The parked cutoff a linked fork promotes on its
                // first ordinary composer dispatch.
                save(
                    state,
                    id,
                    &Context {
                        revision: 1,
                        applied_revision: 1,
                        sources: vec!["echo-source".into()],
                        waiting: vec![Link {
                            session_id: "echo-source".into(),
                            before: 1,
                            title: "Source".into(),
                        }],
                        ..Default::default()
                    },
                )
                .await
                .unwrap();
            }
            _ => {
                use crate::core::{ForkRecord, ForkState};
                let record = ForkRecord {
                    staged_agent: None,
                    source_agent_no: None,
                    source_session_id: "echo-source".into(),
                    source_agent_session_id: "source-thread".into(),
                    message_id: (mode == "fork-from-turn").then(|| "source-answer".into()),
                    point: None,
                    before_seq: Some(1),
                    source_context_generation: None,
                    config: None,
                    operation: id.to_owned(),
                    state: ForkState::Staging,
                };
                hub.stage_fork(id, &record);
                hub.open_fork(id, &record, "Source");
                hub.activate_native_fork(id);
            }
        }
    }

    fn assert_first_echo_projection(
        hub: &Hub,
        id: &str,
        cmid: &str,
        provider: &str,
        blocks: &[serde_json::Value],
    ) {
        use serde_json::json;
        // This is the count armed by Supervisor immediately before
        // handing off CoreCommand::Prompt (including the digest).
        hub.set_pending_echo_blocks(id, cmid, blocks.len());
        for status in [Status::Starting, Status::Running, Status::Busy] {
            hub.set_status(id, status, None);
            hub.project_streamed_runtime_status(id, status, None);
        }
        for (i, block) in blocks.iter().enumerate() {
            hub.push_tagged_from_worker(
                id,
                crate::core::Event::Update {
                    update: json!({"sessionUpdate":"user_message_chunk", "content":block}),
                },
                (i == 0).then(|| cmid.to_owned()),
            );
            hub.project_runtime_status(id, Status::Busy, None);
        }
        let mut remaining = blocks.to_vec();
        for block in blocks {
            let mut replay = json!({"sessionUpdate":"user_message_chunk","messageId":"first-native","content":block});
            crate::prompt_origin::annotate_inbound_user_prompt(&mut replay, provider);
            if !crate::prompt_origin::take_matching_inbound_prompt_echo(&replay, &mut remaining) {
                hub.push_tagged_from_worker(
                    id,
                    crate::core::Event::Update { update: replay },
                    None,
                );
            }
        }
        assert!(remaining.is_empty());
        let (log, _) = hub.snapshot(id).unwrap();
        let prompts: Vec<_> = log
            .iter()
            .filter_map(|env| match &env.event {
                crate::core::Event::Update { update }
                    if update["sessionUpdate"] == "user_message_chunk" =>
                {
                    Some((env, update))
                }
                _ => None,
            })
            .collect();
        assert_eq!(prompts.len(), blocks.len());
        assert_eq!(prompts[0].0.cmid.as_deref(), Some(cmid));
        for (index, (_, update)) in prompts.iter().enumerate() {
            assert_eq!(
                update["promptOrigin"],
                json!({"actor":"human","source":"composer"}),
                "{id}"
            );
            assert!(update.get("autoResumed").is_none(), "{id}");
            assert_eq!(update["content"], blocks[index], "{id}");
        }
    }

    #[test]
    fn only_a_running_injection_holds_a_new_agent() {
        let context = |injection: serde_json::Value| -> Context {
            serde_json::from_value(serde_json::json!({
                "revision": 1, "applied_revision": 1, "sources": [], "injection": injection,
            }))
            .unwrap()
        };
        let carried = context(serde_json::json!({
            "cmid": "context-op", "follows_first_prompt": true, "sources": [],
        }));
        assert!(submitted_running(&carried, Status::Busy));
        assert!(!submitted_running(&carried, Status::Running));
        assert!(!submitted_running(
            &context(serde_json::Value::Null),
            Status::Busy
        ));
    }

    #[test]
    fn account_continuation_waits_only_for_foreground_work() {
        // A finished/cancelled turn may retain background tasks on the old
        // account, and queued prompts carry over to the new agent. Only
        // active foreground work blocks Replace.
        assert!(!continuation_blocked(false, Status::Running));
        assert!(!continuation_blocked(false, Status::Exited));
        assert!(!continuation_blocked(false, Status::Crashed));
        assert!(!continuation_blocked(false, Status::Interrupted));
        assert!(continuation_blocked(true, Status::Running));
        assert!(continuation_blocked(false, Status::Busy));
        assert!(continuation_blocked(false, Status::Starting));
    }

    /// The receipts an accepted Replace records before it settles its source.
    async fn accepted_handoff(
        state: &AppState,
        source: &str,
        destination: &str,
    ) -> (Context, Delivery) {
        let delivery = Delivery {
            session_id: destination.into(),
            state: "accepted".into(),
            source_kept: Some(settlement::MOVING.into()),
            ..Delivery::default()
        };
        let context = Context {
            delivery: Some(delivery.clone()),
            ..Context::default()
        };
        save(state, source, &context).await.unwrap();
        (context, delivery)
    }

    #[tokio::test]
    async fn retire_source_does_not_trash_or_block_on_its_busy_subsession() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        for id in ["old", "new", "child"] {
            fixture.add(id, "codex", false).await;
        }
        state.hub.set_setting(
            "delegation_task:child".into(),
            serde_json::json!({"planner":"old", "task_id":"t1"}),
        );
        state.hub.refresh_session_sidebar_meta("child");
        state.hub.set_continued_from("new", Some("old".into()));
        state.hub.set_status("child", Status::Busy, None);
        let (mut context, mut delivery) = accepted_handoff(state, "old", "new").await;
        retire_source(state, "old", &mut context, &mut delivery).await;
        assert!(delivery.source_trashed, "{:?}", delivery.source_kept);
        assert!(state.hub.session_is_trashed("old"));
        assert!(!state.hub.session_is_trashed("child"));
        let child = state.hub.session_info("child").unwrap().meta;
        assert_eq!(child.parent_session_id.as_deref(), Some("old"));
        assert_eq!(child.sidebar_parent_id.as_deref(), Some("new"));
        assert!(child.trashed_with.is_none());
    }

    #[tokio::test]
    async fn colocated_continuation_saves_the_workspace_base_for_registration() {
        use super::super::colocated_preparation::registration_intent;
        use crate::machine_protocol::{
            ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION, COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION,
            MachineWorkspace,
        };

        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let connect = |protocol| {
            let (tx, rx) = tokio::sync::mpsc::unbounded_channel();
            state.machine_control.install(
                "hawk".into(),
                format!("protocol-{protocol}"),
                true,
                protocol,
                tx,
            );
            rx
        };
        let _current = connect(COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION);
        fixture.add("ordinary", "codex", false).await;
        state.hub.set_agent_session_id("ordinary", "thread".into());
        state.hub.push("ordinary", crate::core::Event::Update {
            update: serde_json::json!({
                "sessionUpdate": "user_message_chunk", "content": {"type": "text", "text": "work"}
            }),
        });
        let ordinary = state.hub.session_info("ordinary").unwrap().meta;
        assert!(state.hub.agent_session_id_for_resume("ordinary").is_some());
        let target: NextAgent = serde_json::from_value(serde_json::json!({
            "provider": "antigravity", "provider_account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
            "machine_id": "hawk", "cwd": "cowboy", "runtime_machine_id": "hawk"
        })).unwrap();
        let workspace = MachineWorkspace {
            id: "cowboy".into(),
            display_name: "Cowboy".into(),
            canonical_path: "/sources/cowboy".into(),
        };
        let account = &target.provider_account_id;

        // A ready colocated source can retain its work even before its first
        // native turn or after its native conversation has been cleared.
        let pending = registration_intent(state, "colocated", "hawk", &workspace, account)
            .unwrap()
            .colocated_pending()
            .unwrap();
        let finalized = pending
            .finalize(
                crate::execution_environment::WorkspaceLocation {
                    id: workspace.id.clone(),
                    worktree_id: "colocated".into(),
                    source_path: workspace.canonical_path.clone(),
                    cwd: "/worktrees/colocated".into(),
                },
                "0123456789abcdef0123456789abcdef".into(),
            )
            .unwrap();
        let mut colocated = ordinary.clone();
        colocated.id = "colocated".into();
        colocated.provider = "antigravity".into();
        colocated.provider_account_id = account.clone();
        colocated.cwd.clone_from(&finalized.workspace.cwd);
        colocated.agent_session_id = None;
        colocated.execution_binding =
            Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(&finalized).unwrap(),
            ));
        assert!(state.hub.project_persisted_session(colocated.clone()));

        for (source, destination) in [(&ordinary, "from-ordinary"), (&colocated, "from-colocated")]
        {
            let base = workspace_base(state, source, &target).unwrap();
            assert_eq!(base.as_deref(), Some(source.id.as_str()));
            save(
                state,
                destination,
                &Context {
                    revision: 1,
                    workspace_base: base,
                    ..Context::default()
                },
            )
            .await
            .unwrap();
            let intent = registration_intent(state, destination, "hawk", &workspace, account)
                .unwrap()
                .colocated_pending()
                .unwrap();
            assert_eq!(intent.base_session_id.as_deref(), Some(source.id.as_str()));
            assert_eq!(intent.include_uncommitted, None);
        }

        // Both selection and registration fail closed on an older peer,
        // including a reconnect after the continuation plan was persisted.
        let _older = connect(ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION);
        for (source, destination) in [(&ordinary, "from-ordinary"), (&colocated, "from-colocated")]
        {
            let error = workspace_base(state, source, &target).unwrap_err();
            assert!(error.contains("updated before it can prepare a forked colocated workspace"));
            assert_eq!(
                registration_intent(state, destination, "hawk", &workspace, account).unwrap_err(),
                error
            );
        }
        let fresh = registration_intent(state, "fresh", "hawk", &workspace, account)
            .unwrap()
            .colocated_pending()
            .unwrap();
        assert_eq!(fresh.base_session_id, None);
        assert_eq!(fresh.include_uncommitted, None);
        let mut other = target.clone();
        other.cwd = "other-project".into();
        assert_eq!(workspace_base(state, &ordinary, &other).unwrap(), None);
        // The same source can still continue into a non-colocated Provider on
        // the original Machine, or into split execution, at their own floor.
        other = target.clone();
        other.provider = "codex".into();
        assert_eq!(
            workspace_base(state, &colocated, &other).unwrap(),
            Some(colocated.id.clone())
        );
        other = target.clone();
        other.runtime_machine_id = Some("ovh".into());
        assert_eq!(
            workspace_base(state, &ordinary, &other).unwrap(),
            Some(ordinary.id.clone())
        );

        // An in-place non-Git colocated session has no Git worktree to branch
        // from, so automatic continuation returns None even when it has a
        // resumable native conversation.
        let _current_in_place =
            connect(crate::machine_protocol::COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION);
        let in_place_pending = registration_intent(state, "in-place", "hawk", &workspace, account)
            .unwrap()
            .colocated_pending()
            .unwrap();
        let in_place_finalized = in_place_pending
            .finalize_with_mode(
                crate::execution_environment::WorkspaceLocation {
                    id: workspace.id.clone(),
                    worktree_id: "in-place".into(),
                    source_path: workspace.canonical_path.clone(),
                    cwd: workspace.canonical_path.clone(),
                },
                "fedcba9876543210fedcba9876543210".into(),
                crate::execution_environment::ColocatedWorkspaceMode::InPlaceNonGit,
            )
            .unwrap();
        let mut in_place = colocated.clone();
        in_place.id = "in-place".into();
        in_place.cwd.clone_from(&workspace.canonical_path);
        in_place.agent_session_id = Some("native-in-place".into());
        in_place.execution_binding =
            Some(crate::execution_environment::ExecutionBinding::from_record(
                serde_json::to_value(&in_place_finalized).unwrap(),
            ));
        assert!(state.hub.project_persisted_session(in_place.clone()));
        assert_eq!(workspace_base(state, &in_place, &target).unwrap(), None);

        // An ordinary (non-colocated) session that ran in a shared non-Git root
        // (cwd == workspace_source_path) also has no isolated worktree to fork.
        let mut ordinary_in_place = ordinary.clone();
        ordinary_in_place.id = "ordinary-in-place".into();
        ordinary_in_place.cwd = workspace.canonical_path.clone();
        ordinary_in_place.workspace_source_path = Some(workspace.canonical_path.clone());
        ordinary_in_place.execution_binding = None;
        ordinary_in_place.agent_session_id = Some("ordinary-non-git-thread".into());
        assert!(
            state
                .hub
                .project_persisted_session(ordinary_in_place.clone())
        );
        assert_eq!(
            workspace_base(state, &ordinary_in_place, &target).unwrap(),
            None
        );
    }

    #[tokio::test]
    async fn carrier_is_recorded_once_and_survives_a_lost_reply() {
        let root = tempfile::tempdir().unwrap();
        let store = crate::store::Store::connect("sqlite::memory:", root.path().join("artifacts"))
            .await
            .unwrap();
        store.migrate().await.unwrap();
        let hub = crate::core::Hub::new();
        let context = serde_json::json!({
            "revision": 2, "applied_revision": 2, "sources": ["source"],
            "injection": {"cmid": "context-op", "follows_first_prompt": true,
                "sources": [{"session_id": "source", "before": 3}]},
        });
        hub.load_settings(vec![(crate::session_context::key("d"), context)]);
        let carrier = |hub: &crate::core::Hub| {
            hub.setting(&crate::session_context::carrier_key("d"))
                .map(|value| value["cmid"].clone())
        };
        claim_carrier_in(&hub, Some(&store), "d", Some("c-1"))
            .await
            .unwrap();
        assert_eq!(carrier(&hub), Some(serde_json::json!("c-1")));
        // Only the first dispatched prompt becomes the carrier.
        claim_carrier_in(&hub, Some(&store), "d", Some("c-2"))
            .await
            .unwrap();
        assert_eq!(carrier(&hub), Some(serde_json::json!("c-1")));
        // A lost reply: storage committed c-1 but memory did not observe it.
        hub.load_settings(vec![(
            crate::session_context::carrier_key("d"),
            serde_json::Value::Null,
        )]);
        claim_carrier_in(&hub, Some(&store), "d", Some("c-1"))
            .await
            .unwrap();
        assert_eq!(carrier(&hub), Some(serde_json::json!("c-1")));
        // Another prompt is refused, refreshes memory, and then goes without links.
        hub.load_settings(vec![(
            crate::session_context::carrier_key("d"),
            serde_json::Value::Null,
        )]);
        assert!(
            claim_carrier_in(&hub, Some(&store), "d", Some("c-3"))
                .await
                .is_err()
        );
        assert_eq!(carrier(&hub), Some(serde_json::json!("c-1")));
        claim_carrier_in(&hub, Some(&store), "d", Some("c-3"))
            .await
            .unwrap();
        // Without durable storage nothing is sent with links.
        let fresh = crate::core::Hub::new();
        fresh.load_settings(vec![(
            crate::session_context::key("d"),
            hub.setting(&crate::session_context::key("d")).unwrap(),
        )]);
        assert!(
            claim_carrier_in(&fresh, None, "d", Some("c-1"))
                .await
                .is_err()
        );
    }
    #[test]
    fn lost_reply_replays_receipt_but_changed_message_cannot_reuse_send_id() {
        let mut request = Send {
            revision: 4,
            operation: "send-1".into(),
            text: "continue".into(),
            content: vec![],
            consume_queued_id: None,
        };
        let context = Context {
            revision: 4,
            delivery: Some(Delivery {
                operation: request.operation.clone(),
                fingerprint: fingerprint(&request),
                session_id: "destination".into(),
                state: "preparing".into(),
                error: None,
                source_trashed: false,
                source_kept: None,
                returned: None,
            }),
            ..Context::default()
        };
        assert_eq!(
            replay(&context, &request).unwrap().unwrap().session_id,
            "destination"
        );
        request.text = "another message".into();
        assert!(replay(&context, &request).is_err());
        request.operation = "send-2".into();
        assert!(replay(&context, &request).is_err());
    }
    #[test]
    fn new_target_is_a_closed_noncredential_contract() {
        let base = serde_json::json!({"provider":"claude-code","provider_account_id":"default","machine_id":"ovh","cwd":"project"});
        let target: NextAgent = serde_json::from_value(base.clone()).unwrap();
        assert!(validate_target(&target, true).is_ok());
        assert!(target.inherit_settings);
        let mut with_credentials = base;
        with_credentials["credentials"] = serde_json::json!("secret");
        assert!(serde_json::from_value::<NextAgent>(with_credentials).is_err());
    }
    #[test]
    fn new_target_options_are_optional_and_bounded() {
        let base = serde_json::json!({"provider":"codex","provider_account_id":"default","machine_id":"ovh","cwd":"project"});
        let target: NextAgent = serde_json::from_value(base.clone()).unwrap();
        // Without options a stored target keeps its previous shape.
        assert!(
            serde_json::to_value(&target)
                .unwrap()
                .get("config")
                .is_none()
        );
        let mut chosen = base.clone();
        chosen["config"] = serde_json::json!({"model": "gpt-5.5", "fast": true});
        let target: NextAgent = serde_json::from_value(chosen).unwrap();
        assert!(validate_target(&target, true).is_ok());
        assert_eq!(
            serde_json::to_value(&target).unwrap()["config"]["fast"],
            true
        );
        let mut nested = base;
        nested["config"] = serde_json::json!({"model": {"id": "x"}});
        let target: NextAgent = serde_json::from_value(nested).unwrap();
        assert!(validate_target(&target, true).is_err());
    }

    #[tokio::test]
    async fn editable_allows_staging_new_agent_with_queued_messages() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        fixture.add("queued-stage", "codex", false).await;
        state.hub.submit(
            "queued-stage",
            "queued work".into(),
            vec![],
            Some("cmid-q".into()),
            &crate::prompt_origin::RequestCaller::Person,
        );
        for status in [
            Status::Crashed,
            Status::Exited,
            Status::Running,
            Status::Interrupted,
        ] {
            state.hub.set_status("queued-stage", status, None);
            let info = state.hub.session_info("queued-stage").unwrap();
            assert_eq!(info.queue_count, 1);
            assert!(
                editable(&info, &Context::default(), true).is_ok(),
                "staging new_agent must succeed when status={status:?} and queue_count=1"
            );
        }
        // Running injection still blocks staging a new agent.
        state.hub.set_status("queued-stage", Status::Busy, None);
        let busy_info = state.hub.session_info("queued-stage").unwrap();
        let injected = Context {
            injection: Some(Injection {
                cmid: "context-in-flight".into(),
                sources: vec![],
                follows_first_prompt: true,
            }),
            ..Context::default()
        };
        assert!(editable(&busy_info, &injected, true).is_err());
    }

    #[tokio::test]
    async fn replace_carries_drafts_and_queue_and_cancel_restores_drafts() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (sched_tx, mut sched_rx) = tokio::sync::mpsc::channel(16);
        state.hub.set_scheduler_tx(sched_tx);
        let owner = fixture
            .add("src-replace", "codex", false)
            .await
            .owner_user_id
            .unwrap();
        fixture.add("dst-replace", "codex", false).await;
        state.hub.set_status("src-replace", Status::Crashed, None);
        state.hub.set_status("dst-replace", Status::Starting, None);
        state
            .hub
            .set_continued_from("dst-replace", Some("src-replace".into()));

        let caller = crate::prompt_origin::RequestCaller::Person;
        let img = vec![serde_json::json!({"type":"image","mimeType":"image/png","data":"AQID"})];
        state.hub.add_draft(
            "src-replace",
            "keep plain draft".into(),
            img.clone(),
            Some("d-plain".into()),
            &caller,
        );
        let fire_at = chrono::Utc::now().timestamp_millis() + 120_000;
        state.hub.schedule_draft(
            "src-replace",
            None,
            Some("d-sched".into()),
            "keep scheduled draft".into(),
            img.clone(),
            fire_at,
            crate::core::Delivery::Back,
            &caller,
        );
        let _ = sched_rx.try_recv();
        state.hub.submit(
            "src-replace",
            "queued bootstrap".into(),
            img.clone(),
            Some("q-1".into()),
            &caller,
        );
        state.hub.submit(
            "src-replace",
            "queued followup".into(),
            vec![],
            Some("q-2".into()),
            &caller,
        );
        let (src_q, src_d) = state.hub.queue_and_drafts("src-replace", |_| true).unwrap();
        let q1_id = src_q[0].id.clone();
        let sched_id = src_d[1].id.clone();

        let next_agent: NextAgent = serde_json::from_value(serde_json::json!({
            "provider": "codex",
            "provider_account_id": "default",
            "machine_id": "hawk",
            "cwd": "project"
        }))
        .unwrap();
        let staged_ctx = Context {
            revision: 1,
            applied_revision: 0,
            next_agent: Some(next_agent),
            ..Context::default()
        };
        // resolve_send_payload resolves empty text/content from consume_queued_id
        // and rejects unknown queued IDs or links-only consume_queued_id.
        let empty_req = Send {
            revision: 1,
            operation: "op-replace".into(),
            text: String::new(),
            content: vec![],
            consume_queued_id: Some(q1_id.clone()),
        };
        let (resolved_text, resolved_content, _, admitted_consumed) =
            resolve_send_payload(state, "src-replace", &staged_ctx, &empty_req).unwrap();
        assert_eq!(resolved_text, "queued bootstrap");
        assert_eq!(resolved_content, img);
        assert_eq!(
            admitted_consumed.as_ref().map(|a| a.id.as_str()),
            Some(q1_id.as_str())
        );

        // Client-supplied non-empty text/content that disagrees with consume_queued_id is rejected upfront.
        let mismatched_req = Send {
            revision: 1,
            operation: "op-mismatch".into(),
            text: "different text".into(),
            content: vec![],
            consume_queued_id: Some(q1_id.clone()),
        };
        assert!(
            resolve_send_payload(state, "src-replace", &staged_ctx, &mismatched_req)
                .unwrap_err()
                .contains("changed before sending")
        );

        let missing_req = Send {
            revision: 1,
            operation: "op-replace".into(),
            text: "hi".into(),
            content: vec![],
            consume_queued_id: Some("no-such-qid".into()),
        };
        assert!(resolve_send_payload(state, "src-replace", &staged_ctx, &missing_req).is_err());
        assert!(
            resolve_send_payload(state, "src-replace", &Context::default(), &empty_req).is_err()
        );

        let principal = ProductPrincipal {
            user_id: owner.clone(),
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        let delivery = Delivery {
            operation: "op-replace".into(),
            fingerprint: fingerprint(&empty_req),
            session_id: "dst-replace".into(),
            state: "preparing".into(),
            ..Default::default()
        };
        let mut src_ctx = staged_ctx.clone();
        src_ctx.delivery = Some(delivery.clone());
        save(state, "src-replace", &src_ctx).await.unwrap();
        let dst_ctx = Context {
            revision: 2,
            applied_revision: 2,
            delivery: Some(delivery.clone()),
            injection: Some(Injection {
                cmid: "context-op-replace".into(),
                sources: vec![],
                follows_first_prompt: true,
            }),
            ..Default::default()
        };
        save(state, "dst-replace", &dst_ctx).await.unwrap();
        while sched_rx.try_recv().is_ok() {}

        let receipt = dispatch_prepared_context(
            state,
            &caller,
            "src-replace",
            "dst-replace",
            src_ctx,
            dst_ctx,
            vec![],
            delivery,
            resolved_text,
            resolved_content,
            admitted_consumed,
            "context-op-replace".into(),
        )
        .await
        .unwrap();
        assert_eq!(receipt.state, "accepted");
        assert!(state.hub.session_is_trashed("src-replace"));

        // Verify atomic SQL persistence directly in Store (no write-behind loop in unit fixture).
        let persisted = state.store.as_ref().unwrap().load_all().await.unwrap();
        let persisted_src = persisted
            .iter()
            .find(|s| s.meta.id == "src-replace")
            .unwrap();
        let persisted_dst = persisted
            .iter()
            .find(|s| s.meta.id == "dst-replace")
            .unwrap();
        assert!(persisted_src.queue.is_empty());
        assert!(persisted_src.drafts.is_empty());
        assert_eq!(
            persisted_dst
                .queue
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["queued bootstrap", "queued followup"]
        );
        assert_eq!(
            persisted_dst
                .drafts
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep plain draft", "keep scheduled draft"]
        );

        let (src_q_after, src_d_after) =
            state.hub.queue_and_drafts("src-replace", |_| true).unwrap();
        assert!(src_q_after.is_empty());
        assert!(src_d_after.is_empty());

        let (dst_q_after, dst_d_after) =
            state.hub.queue_and_drafts("dst-replace", |_| true).unwrap();
        assert_eq!(
            dst_q_after
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["queued bootstrap", "queued followup"]
        );
        assert_eq!(
            dst_d_after
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep plain draft", "keep scheduled draft"]
        );
        assert_eq!(dst_d_after[0].content, img);
        assert_eq!(dst_d_after[1].id, sched_id);

        // Verify draft timer was cancelled on source and armed on destination.
        let mut draft_cmds = Vec::new();
        while let Ok(cmd) = sched_rx.try_recv() {
            if matches!(
                cmd,
                crate::scheduler::ScheduleCmd::CancelDraft { .. }
                    | crate::scheduler::ScheduleCmd::ArmDraft { .. }
            ) {
                draft_cmds.push(cmd);
            }
        }
        assert!(matches!(
            draft_cmds.as_slice(),
            [
                crate::scheduler::ScheduleCmd::CancelDraft { session_id: s1, draft_id: d1 },
                crate::scheduler::ScheduleCmd::ArmDraft { session_id: s2, draft_id: d2, fire_at_ms: f }
            ] if s1 == "src-replace" && d1 == &sched_id && s2 == "dst-replace" && d2 == &sched_id && *f == fire_at
        ));

        // Cancel Switch MUST succeed WITHOUT removing the carried queued row
        // `queued followup`, even if dst-replace is ALREADY in Trash!
        super::session_trash::retire(state, &principal, "dst-replace")
            .await
            .unwrap();
        assert!(state.hub.session_is_trashed("dst-replace"));
        let auth = AuthenticatedProductRequest {
            principal: principal.clone(),
            cookie_session: None,
            device_identity: None,
            permissions: state.hub.observe_product_permissions("owner"),
            caller: caller.clone(),
        };
        let cancel_resp = cancel::cancel(
            State(state.clone()),
            Extension(auth.clone()),
            Path("dst-replace".into()),
            Json(cancel::CancelRequest {
                operation: "op-replace".into(),
            }),
        )
        .await;
        assert_eq!(cancel_resp.status(), StatusCode::OK);
        assert!(!state.hub.session_is_trashed("src-replace"));
        assert!(state.hub.session_is_trashed("dst-replace"));
        let (src_q_restored, src_d_restored) =
            state.hub.queue_and_drafts("src-replace", |_| true).unwrap();
        let (dst_q_restored, dst_d_restored) =
            state.hub.queue_and_drafts("dst-replace", |_| true).unwrap();
        assert!(dst_q_restored.is_empty());
        assert!(dst_d_restored.is_empty());
        assert_eq!(
            src_q_restored
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["queued followup"]
        );
        assert_eq!(
            src_d_restored
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep plain draft", "keep scheduled draft"]
        );
        assert_eq!(
            src_d_restored[1].schedule.as_ref().unwrap().fire_at_ms,
            fire_at
        );

        // Verify SQL store also reflects atomic cancel restoration!
        let persisted_after_cancel = state.store.as_ref().unwrap().load_all().await.unwrap();
        let sql_src = persisted_after_cancel
            .iter()
            .find(|s| s.meta.id == "src-replace")
            .unwrap();
        let sql_dst = persisted_after_cancel
            .iter()
            .find(|s| s.meta.id == "dst-replace")
            .unwrap();
        assert!(sql_dst.queue.is_empty());
        assert!(sql_dst.drafts.is_empty());
        assert_eq!(
            sql_src
                .queue
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["queued followup"]
        );
        assert_eq!(
            sql_src
                .drafts
                .iter()
                .map(|m| m.text.as_str())
                .collect::<Vec<_>>(),
            vec!["keep plain draft", "keep scheduled draft"]
        );

        // Simulate a crash-before-restore replay: a legacy/partial cancelled
        // destination that still has an un-restored draft in Trash.
        // Replaying Cancel Switch MUST idempotently restore it to src-replace.
        super::session_trash::restore(state, &principal, &[], &["dst-replace".into()]).unwrap();
        state
            .store
            .as_ref()
            .unwrap()
            .set_sessions_trashed_with_cascade(&["dst-replace".into()], None, &[])
            .await
            .unwrap();
        state.hub.add_draft(
            "dst-replace",
            "stranded draft".into(),
            vec![],
            Some("d-strand".into()),
            &caller,
        );
        let (_, dst_strand_d) = state.hub.queue_and_drafts("dst-replace", |_| true).unwrap();
        state
            .store
            .as_ref()
            .unwrap()
            .update_pending("dst-replace", &[], &dst_strand_d)
            .await
            .unwrap();
        super::session_trash::retire(state, &principal, "dst-replace")
            .await
            .unwrap();
        let replay_resp = cancel::cancel(
            State(state.clone()),
            Extension(auth),
            Path("dst-replace".into()),
            Json(cancel::CancelRequest {
                operation: "op-replace".into(),
            }),
        )
        .await;
        assert_eq!(replay_resp.status(), StatusCode::OK);
        let (_, dst_d_replayed) = state.hub.queue_and_drafts("dst-replace", |_| true).unwrap();
        let (_, src_d_replayed) = state.hub.queue_and_drafts("src-replace", |_| true).unwrap();
        assert!(dst_d_replayed.is_empty());
        assert!(src_d_replayed.iter().any(|d| d.text == "stranded draft"));
        let persisted_after_replay = state.store.as_ref().unwrap().load_all().await.unwrap();
        assert!(
            persisted_after_replay
                .iter()
                .find(|s| s.meta.id == "dst-replace")
                .unwrap()
                .drafts
                .is_empty()
        );
        assert!(
            persisted_after_replay
                .iter()
                .find(|s| s.meta.id == "src-replace")
                .unwrap()
                .drafts
                .iter()
                .any(|d| d.text == "stranded draft")
        );
    }

    #[tokio::test]
    async fn deliver_blocks_busy_starting_in_flight_and_links_only_queue() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let owner = fixture
            .add("deliver-guard", "codex", false)
            .await
            .owner_user_id
            .unwrap();
        let auth = AuthenticatedProductRequest {
            principal: ProductPrincipal {
                user_id: owner,
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            cookie_session: None,
            device_identity: None,
            permissions: state.hub.observe_product_permissions("owner"),
            caller: crate::prompt_origin::RequestCaller::Person,
        };
        state.hub.submit(
            "deliver-guard",
            "queued item".into(),
            vec![],
            Some("cmid-q".into()),
            &auth.caller,
        );

        // 1. Links-only with queued > 0 stays blocked.
        save(
            state,
            "deliver-guard",
            &Context {
                revision: 1,
                applied_revision: 1,
                waiting: vec![Link {
                    session_id: "deliver-guard".into(),
                    before: 1,
                    title: "Self".into(),
                }],
                ..Default::default()
            },
        )
        .await
        .unwrap();
        let err = deliver(
            state.clone(),
            auth.clone(),
            "deliver-guard".into(),
            Send {
                revision: 1,
                operation: "op-links-queued".into(),
                text: "hello".into(),
                content: vec![],
                consume_queued_id: None,
            },
        )
        .await
        .unwrap_err();
        assert!(err.contains("resolve its queue"), "got: {err}");

        // 2. Replace with Busy or Starting stays blocked.
        let next_agent: NextAgent = serde_json::from_value(serde_json::json!({
            "provider": "codex",
            "provider_account_id": "default",
            "machine_id": "hawk",
            "cwd": "project"
        }))
        .unwrap();
        save(
            state,
            "deliver-guard",
            &Context {
                revision: 2,
                applied_revision: 1,
                next_agent: Some(next_agent),
                ..Default::default()
            },
        )
        .await
        .unwrap();
        for status in [Status::Busy, Status::Starting] {
            state.hub.set_status("deliver-guard", status, None);
            let err = deliver(
                state.clone(),
                auth.clone(),
                "deliver-guard".into(),
                Send {
                    revision: 2,
                    operation: format!("op-{status:?}"),
                    text: "start".into(),
                    content: vec![],
                    consume_queued_id: None,
                },
            )
            .await
            .unwrap_err();
            assert!(
                err.contains("Wait for this agent to finish"),
                "status={status:?}: {err}"
            );
        }

        // 3. The rows may already have been sent, and nothing would pause the
        // session that gets them.
        let view = crate::core::ActorView {
            needs_person: true,
            ..Default::default()
        };
        state.hub.show_actor("deliver-guard", Some(view));
        let person = crate::prompt_origin::RequestCaller::Person;
        let program = crate::prompt_origin::RequestCaller::agent("other");
        for (caller, refused) in [
            (program, crate::core::PAUSE_NEEDS_A_PERSON),
            (person, "Wait for this agent to finish"),
        ] {
            let auth = AuthenticatedProductRequest {
                caller,
                ..auth.clone()
            };
            let request = Send {
                revision: 2,
                operation: "op-settled".into(),
                text: "start".into(),
                content: vec![],
                consume_queued_id: None,
            };
            let sent = deliver(state.clone(), auth, "deliver-guard".into(), request);
            let err = sent.await.unwrap_err();
            assert!(err.contains(refused), "{err}");
        }
    }

    #[tokio::test]
    async fn contended_replace_and_cancel_replay_retry_and_fail_closed() {
        let fixture = super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let owner = fixture
            .add("src-contend", "codex", false)
            .await
            .owner_user_id
            .unwrap();
        fixture.add("dst-contend", "codex", false).await;
        let caller = crate::prompt_origin::RequestCaller::Person;
        let principal = ProductPrincipal {
            user_id: owner,
            username: "owner".into(),
            role: crate::admin::AdminRole::Owner,
        };
        let auth = AuthenticatedProductRequest {
            principal,
            cookie_session: None,
            device_identity: None,
            permissions: state.hub.observe_product_permissions("owner"),
            caller: caller.clone(),
        };

        state.hub.add_draft(
            "src-contend",
            "must not be left behind".into(),
            vec![],
            Some("d-contend".into()),
            &caller,
        );
        state.hub.submit(
            "src-contend",
            "queued row".into(),
            vec![],
            Some("q-contend".into()),
            &caller,
        );
        let (src_q, src_d) = state.hub.queue_and_drafts("src-contend", |_| true).unwrap();
        let draft_id = src_d[0].id.clone();
        let queued_id = src_q[0].id.clone();
        state
            .store
            .as_ref()
            .unwrap()
            .update_pending("src-contend", &src_q, &src_d)
            .await
            .unwrap();

        let delivery = Delivery {
            operation: "op-contend".into(),
            session_id: "dst-contend".into(),
            state: "preparing".into(),
            ..Delivery::default()
        };
        let src_ctx = Context {
            revision: 1,
            delivery: Some(delivery.clone()),
            ..Default::default()
        };
        let dst_ctx = Context {
            revision: 1,
            delivery: Some(delivery.clone()),
            ..Default::default()
        };
        save(state, "src-contend", &src_ctx).await.unwrap();
        save(state, "dst-contend", &dst_ctx).await.unwrap();

        // 1) Hold an active in-flight pending commit on src-contend for the
        //    entire retry budget -> finalize_delivery_contexts MUST fail closed
        //    and MUST NOT save `accepted` or strand drafts on source.
        let (_, _, hold_guard) = state
            .hub
            .stage_atomic_draft_removal("src-contend", &draft_id)
            .expect("stage contention fence");
        let err = finalize_delivery_contexts(
            state,
            &caller,
            "src-contend",
            "dst-contend",
            src_ctx.clone(),
            dst_ctx.clone(),
            vec![],
            delivery.clone(),
            Some(&crate::core::session_continuation::AdmittedQueuedConsume {
                id: queued_id.clone(),
                text: "queued row".into(),
                content: vec![],
            }),
        )
        .await
        .unwrap_err();
        assert!(err.contains("still in progress"), "got: {err}");
        assert_eq!(
            crate::session_context::read(&state.hub, "src-contend")
                .unwrap()
                .delivery
                .unwrap()
                .state,
            "preparing",
            "contended transfer must never record accepted on source"
        );
        assert_eq!(
            crate::session_context::read(&state.hub, "dst-contend")
                .unwrap()
                .delivery
                .unwrap()
                .state,
            "preparing",
            "contended transfer must never record accepted on destination"
        );
        let (q_still, d_still) = state.hub.queue_and_drafts("src-contend", |_| true).unwrap();
        assert_eq!(q_still.len(), 1);
        assert_eq!(d_still.len(), 1);
        drop(hold_guard);

        // 2) Short-lived contention that clears during backoff MUST retry and succeed.
        let (_, _, transient_guard) = state
            .hub
            .stage_atomic_draft_removal("src-contend", &draft_id)
            .expect("stage transient fence");
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(35)).await;
            drop(transient_guard);
        });
        let carried = transfer_pending_durably(
            state,
            "src-contend",
            "dst-contend",
            Some(&crate::core::session_continuation::AdmittedQueuedConsume {
                id: queued_id,
                text: "queued row".into(),
                content: vec![],
            }),
            &caller,
        )
        .await
        .expect("transient contention should succeed on retry");
        assert!(carried.is_empty());
        let (src_q_after, src_d_after) =
            state.hub.queue_and_drafts("src-contend", |_| true).unwrap();
        let (_, dst_d_after) = state.hub.queue_and_drafts("dst-contend", |_| true).unwrap();
        assert!(src_q_after.is_empty());
        assert!(src_d_after.is_empty());
        assert_eq!(dst_d_after.len(), 1);
        assert_eq!(dst_d_after[0].text, "must not be left behind");

        // 3) Cancel replay draft restoration MUST also fail closed when contended
        //    instead of returning OK with drafts still stranded on destination.
        let cancelled_dst_ctx = Context {
            revision: 2,
            applied_revision: 2,
            delivery: Some(Delivery {
                operation: "op-contend".into(),
                session_id: "dst-contend".into(),
                state: "cancelled".into(),
                returned: Some(crate::session_context::Returned {
                    source_session_id: "src-contend".into(),
                    text: "boot".into(),
                    content: vec![],
                }),
                ..Delivery::default()
            }),
            ..Default::default()
        };
        save(state, "dst-contend", &cancelled_dst_ctx)
            .await
            .unwrap();
        let (_, _, cancel_hold) = state
            .hub
            .stage_atomic_draft_removal("dst-contend", &dst_d_after[0].id)
            .expect("stage cancel replay contention fence");
        let resp = cancel::cancel(
            State(state.clone()),
            Extension(auth),
            Path("dst-contend".into()),
            Json(cancel::CancelRequest {
                operation: "op-contend".into(),
            }),
        )
        .await;
        assert_ne!(
            resp.status(),
            StatusCode::OK,
            "contended cancel replay must fail closed while drafts remain on destination"
        );
        let (_, dst_d_still) = state.hub.queue_and_drafts("dst-contend", |_| true).unwrap();
        assert_eq!(dst_d_still.len(), 1);
        drop(cancel_hold);
    }
}
