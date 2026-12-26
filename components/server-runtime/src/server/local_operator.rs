//! Private host transport. This router is never merged into the TCP router.

use super::home_domains::{
    Domain, HomeDomains, Target,
    doubts::{self, Doubt},
};
use super::session_actor::service::runs::{Begin, Request as SessionRequest, SessionMoves};
use super::transcript_moves::{Request as TranscriptRequest, TranscriptMoves};
use super::*;
use crate::local_operator::{Grant, SOCKET_NAME, directory, private_file, uid};
use crate::store::session_marks::Side;
use axum::extract::connect_info::Connected;
use std::fs::File;
use std::os::unix::fs::{FileTypeExt as _, MetadataExt as _, PermissionsExt as _};
use std::sync::atomic::{AtomicBool, Ordering};
use tokio::net::UnixListener;

#[derive(Clone)]
struct Peer(Option<u32>);

impl Connected<axum::serve::IncomingStream<'_, UnixListener>> for Peer {
    fn connect_info(stream: axum::serve::IncomingStream<'_, UnixListener>) -> Self {
        Self(
            stream
                .io()
                .peer_cred()
                .ok()
                .map(|credential| credential.uid()),
        )
    }
}

#[derive(Clone)]
struct Boundary {
    directory: PathBuf,
    live: Arc<AtomicBool>,
}

async fn authenticate(
    State(boundary): State<Boundary>,
    ConnectInfo(Peer(peer_uid)): ConnectInfo<Peer>,
    mut request: axum::extract::Request,
    next: middleware::Next,
) -> Response {
    let grant = peer_uid.and_then(|peer_uid| {
        Grant::capture(&boundary.directory, peer_uid, Arc::clone(&boundary.live)).ok()
    });
    let Some(grant) = grant else {
        return (
            StatusCode::FORBIDDEN,
            "Local Operator delegation is disabled or this host identity is not authorized",
        )
            .into_response();
    };
    request.extensions_mut().insert(Arc::new(grant));
    next.run(request).await
}

async fn status(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    no_store_json(
        StatusCode::OK,
        serde_json::json!({
            "schema":1, "service_id":state.service_id, "actor":grant.actor(), "transport":"unix-peer-credentials",
        }),
    )
}

/// Every session, as the Web UI's list shows it to an owner.
async fn sessions(State(state): State<Arc<AppState>>) -> Response {
    no_store_json(
        StatusCode::OK,
        serde_json::json!({"schema":1, "sessions": state.hub.session_list()}),
    )
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct SessionProviderUpdate {
    /// Cancel a running turn instead of refusing a busy session.
    #[serde(default)]
    force: bool,
    /// Update once the current work finishes.
    #[serde(default)]
    when_idle: bool,
}

/// Move one session to its Machine's newest installed Provider release
/// through the same gates as the Web UI's Reload. An exited session is only
/// re-pinned; a busy one is updated after its turn (`when_idle`) or after
/// cancelling it (`force`).
async fn session_provider_update(
    State(state): State<Arc<AppState>>,
    Path(session_id): Path<String>,
    Json(request): Json<SessionProviderUpdate>,
) -> Response {
    let Some(info) = state.hub.session_info(&session_id) else {
        return (StatusCode::NOT_FOUND, "unknown session").into_response();
    };
    // A managed child serves exactly one call on its parent's binding and is
    // retired once that call finishes. Reloading it cannot help the call and,
    // once its execution lifetime is gone, only leaves it crashed.
    if state.hub.is_managed_child(&session_id) {
        return (
            StatusCode::CONFLICT,
            "managed child sessions keep their Provider release until they are retired",
        )
            .into_response();
    }
    let meta = info.meta;
    let target = match session_upgrade_target(&state, &meta).await {
        Ok(target) => target,
        Err(error) => return (StatusCode::CONFLICT, error).into_response(),
    };
    let reply = |code, state_name: &str| {
        no_store_json(
            code,
            serde_json::json!({
                "schema":1, "session":session_id, "state":state_name,
                "from":meta.provider_version, "to":target.version,
            }),
        )
    };
    if target.digest == meta.provider_generation_digest {
        return reply(StatusCode::OK, "current");
    }
    let busy = matches!(meta.status, Status::Busy | Status::Starting)
        || state.hub.session_has_in_flight_prompt(&session_id);
    if busy && !(request.force || request.when_idle) {
        return (
            StatusCode::CONFLICT,
            "session is busy; pass force to cancel its turn or when_idle to update after it",
        )
            .into_response();
    }
    if busy || request.when_idle {
        // The update pass applies a requested update as soon as the session
        // is idle, through the same fenced reload.
        state.hub.set_provider_update_when_idle(&session_id, true);
        if busy && request.force {
            if let Err(error) = state.supervisor.send(&session_id, AgentCommand::Cancel) {
                state.hub.set_provider_update_when_idle(&session_id, false);
                return (
                    StatusCode::CONFLICT,
                    format!("cancelling the turn failed: {error}"),
                )
                    .into_response();
            }
            tracing::info!(session = %session_id, "local Operator cancelled a turn to update its Provider");
            return reply(StatusCode::ACCEPTED, "cancelled_then_update");
        }
        return reply(StatusCode::ACCEPTED, "after_turn");
    }
    let live_worker = state
        .runtime_router
        .runtime(&meta.machine_id)
        .is_some_and(|runtime| runtime.has_worker(&meta.id));
    // Host operators share the same maintenance boundary as UI and automatic
    // updates. A dormant re-pin only changes metadata; recovery may allocate.
    let _maintenance: Box<dyn Send> = if meta.status == Status::Exited && !live_worker {
        match session_reclaim::decisions(&meta.machine_id).try_lock_owned() {
            Ok(lease) => Box::new(lease),
            Err(_) => return (StatusCode::CONFLICT, "maintenance is finishing").into_response(),
        }
    } else {
        match session_maintenance::reload_lease(&state, &session_id) {
            Ok(lease) => lease,
            Err(error) => return (StatusCode::CONFLICT, error).into_response(),
        }
    };
    let _fence = match ProviderReloadFence::acquire(
        &state.plugin_lifecycle_fences,
        (meta.machine_id.clone(), meta.provider.clone()),
    ) {
        Ok(fence) => fence,
        Err(error) => return (StatusCode::CONFLICT, error).into_response(),
    };
    // An exited session whose worker survives is reloaded, never re-pinned:
    // the worker's release would reconcile a re-pin straight back.
    let result = if meta.status == Status::Exited && !live_worker {
        repin_dormant_session(&state, &meta, &target)
            .await
            .map(|()| "repinned")
    } else {
        apply_session_provider_reload(&state, &meta, &target, false)
            .await
            .map(|()| "updating")
    };
    match result {
        Ok(state_name) => {
            tracing::info!(session = %session_id, version = %target.version, state = state_name,
                "local Operator updated a session's Provider");
            reply(StatusCode::ACCEPTED, state_name)
        }
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

async fn install(
    State(state): State<Arc<AppState>>,
    Path((machine, plugin)): Path<(String, String)>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<PluginInstallRequest>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    tracing::info!(actor = ?approval.actor(), "local Operator requested Plugin installation");
    plugin_install::confirmed_install(
        Arc::clone(&state.plugins),
        machine,
        plugin,
        request,
        approval,
    )
    .await
}

async fn reconcile_component(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(component): Json<crate::machine_protocol::ComponentId>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    tracing::info!(actor = ?approval.actor(), %machine, ?component,
        "local Operator requested signed component reconciliation");
    api_machine_reconcile_one(State(state), Path(machine), Json(component)).await
}

async fn update_npm_component(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(component): Json<crate::machine_protocol::ComponentId>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    tracing::info!(actor = ?approval.actor(), %machine, ?component,
        "local Operator requested npm component update");
    api_machine_update_npm(State(state), Path(machine), Json(component)).await
}

async fn project_request(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<crate::machine_protocol::projects::Request>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    projects::request(State(state), Path(machine), Json(request)).await
}

async fn project_policy(
    State(state): State<Arc<AppState>>,
    Path(machine): Path<String>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<projects::PolicyUpdate>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    projects::update_policy(State(state), Path(machine), Json(request)).await
}

/// The parts of the Controller that can be in the Home ledger.
type Domains = Option<Arc<HomeDomains>>;

const NO_HOME: (StatusCode, &str) = (StatusCode::CONFLICT, "no Home is open");

async fn home_domains(
    State(state): State<Arc<AppState>>,
    Extension(domains): Extension<Domains>,
) -> Response {
    let Some(domains) = domains else {
        return without_home(&state).await;
    };
    match domains.status().await {
        Ok(status) => no_store_json(StatusCode::OK, status),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")).into_response(),
    }
}

/// What a person has to settle also while no Home is open.
async fn without_home(state: &AppState) -> Response {
    let doubts = match &state.store {
        Some(store) => doubts::shown(store).await,
        None => Ok(serde_json::Map::new()),
    };
    match doubts {
        Ok(doubts) if doubts.is_empty() => NO_HOME.into_response(),
        Ok(doubts) => {
            let shown = serde_json::json!({"schema": 1, "home": "closed", "domains": doubts});
            no_store_json(StatusCode::OK, shown)
        }
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")).into_response(),
    }
}

/// Say which store is right about the holds or the Machines. Both are unavailable until
/// then, and this works without an open Home.
async fn settle_doubt(
    state: Arc<AppState>,
    grant: Arc<Grant>,
    doubt: Doubt,
    request: DomainMove,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    tracing::info!(actor = ?grant.actor(), ?doubt, to = ?request.to, "local Operator settles a doubt");
    match doubts::settle(state, doubt, request.to, request.accept).await {
        Ok(()) => no_store_json(StatusCode::OK, serde_json::json!({"settled": true})),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

async fn settle_holds(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<DomainMove>,
) -> Response {
    settle_doubt(state, grant, Doubt::Holds, request).await
}

async fn settle_machines(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<DomainMove>,
) -> Response {
    settle_doubt(state, grant, Doubt::Machines, request).await
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct DomainMove {
    to: Target,
    /// Only after a restore: the choice about what differs, as shown.
    accept: Option<String>,
}

/// Move one domain into the Home ledger, or back to its first place. Nothing
/// else moves one. A repeat after a lost answer is safe.
async fn move_domain(
    state: State<Arc<AppState>>,
    Extension(domains): Extension<Domains>,
    Extension(grant): Extension<Arc<Grant>>,
    Path(domain): Path<Domain>,
    Json(request): Json<DomainMove>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(domains) = domains else {
        if domain == Domain::Usage
            && request.accept.is_some()
            && crate::ledger_format::READER >= crate::ledger_format::USAGE
        {
            return settle_doubt(state.0, grant, Doubt::Usage, request).await;
        }
        return NO_HOME.into_response();
    };
    tracing::info!(actor = ?grant.actor(), ?domain, to = ?request.to, "local Operator moves a domain");
    let moved = match request.accept {
        Some(accept) => domains.settle(domain, request.to, accept).await,
        None => domains.move_to(domain, request.to).await,
    };
    match moved {
        Err(_) => (StatusCode::CONFLICT, "another move is running").into_response(),
        Ok(Err(error)) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
        Ok(Ok(())) => home_domains(state, Extension(Some(domains))).await,
    }
}

/// How many old copies the main Store has of drafts that were deleted for ever.
/// Counts only, and it changes nothing.
async fn deleted_drafts(State(state): State<Arc<AppState>>) -> Response {
    let Some(store) = &state.store else {
        return StatusCode::CONFLICT.into_response();
    };
    match store.old_copies_of_deleted_drafts().await {
        Ok(found) => no_store_json(StatusCode::OK, serde_json::json!(found)),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EraseDrafts {
    /// How many `deleted_drafts` has shown.
    drafts: usize,
}

/// Erase those copies. Nothing else does it, and it cannot be undone.
async fn erase_deleted_drafts(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<EraseDrafts>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::CONFLICT.into_response();
    };
    tracing::info!(actor = ?grant.actor(), drafts = request.drafts, "local Operator erases old copies of deleted drafts");
    match store
        .erase_old_copies_of_deleted_drafts(request.drafts)
        .await
    {
        Ok(erased) => no_store_json(StatusCode::OK, serde_json::json!({"erased": erased})),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

#[derive(Deserialize, Default)]
#[serde(deny_unknown_fields)]
struct BrokenSession {
    #[serde(default)]
    lose_unstored_output: bool,
}

/// Delete a session whose history no start can read any more.
async fn delete_broken_session(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Path(session_id): Path<String>,
    Json(request): Json<BrokenSession>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    tracing::info!(actor = ?grant.actor(), session = %session_id, "local Operator deletes a broken session");
    match super::broken_session::delete(&state, &session_id, request.lose_unstored_output).await {
        Ok(()) => no_store_json(StatusCode::OK, serde_json::json!({"deleted": session_id})),
        Err(error) => (StatusCode::CONFLICT, error).into_response(),
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct EndedSubagent {
    it_has_ended: bool,
}

/// A person says that a subagent has ended of which no Machine can tell. From then on
/// nothing waits for it, also not the removal of the browser profile of its account.
async fn end_subagent(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Path(subagent): Path<String>,
    Json(request): Json<EndedSubagent>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if !request.it_has_ended {
        return (StatusCode::CONFLICT, "confirm it with it_has_ended").into_response();
    }
    tracing::info!(actor = ?grant.actor(), %subagent, "local Operator says that a subagent has ended");
    let now = chrono::Utc::now().timestamp_millis();
    match store.end_subagent_by_hand(&subagent, now).await {
        Ok(true) => no_store_json(StatusCode::OK, serde_json::json!({"ended": subagent})),
        Ok(false) => (
            StatusCode::CONFLICT,
            "no subagent with this id waits for its end",
        )
            .into_response(),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

/// What a person keeps. Nothing is settled without it.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Keep {
    keep: Side,
}

fn shown(shown: anyhow::Result<serde_json::Value>) -> Response {
    match shown {
        Ok(value) => no_store_json(StatusCode::OK, value),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

/// The two sides of a session that the start left out.
async fn held_session(
    State(state): State<Arc<AppState>>,
    Extension(domains): Extension<Domains>,
    Path(session_id): Path<String>,
) -> Response {
    let (Some(store), Some(domains)) = (&state.store, domains) else {
        return NO_HOME.into_response();
    };
    shown(
        store
            .show_held_session(&domains.ledger().0, &session_id)
            .await,
    )
}

async fn settle_held_session(
    State(state): State<Arc<AppState>>,
    Extension(domains): Extension<Domains>,
    Extension(grant): Extension<Arc<Grant>>,
    Path(session_id): Path<String>,
    Json(request): Json<Keep>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let (Some(store), Some(domains)) = (&state.store, domains) else {
        return NO_HOME.into_response();
    };
    let (ledger, by) = (domains.ledger().0, serde_json::json!(grant.actor()));
    let settled = store.settle_held_session(&ledger, &session_id, request.keep, &by);
    let settled = settled.await.map(|()| {
        serde_json::json!({
            "session_id": session_id, "kept": request.keep, "from": "the next start",
        })
    });
    shown(settled)
}

/// Why no session at all may send anything. This needs no Home.
async fn session_hold(State(state): State<Arc<AppState>>) -> Response {
    match &state.store {
        Some(store) => shown(store.show_hold().await),
        None => StatusCode::NOT_FOUND.into_response(),
    }
}

async fn release_sessions(
    State(state): State<Arc<AppState>>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<Keep>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(store) = &state.store else {
        return StatusCode::NOT_FOUND.into_response();
    };
    if request.keep != Side::Hub {
        let refusal = "to keep the actors, bring their ledger back and restart";
        return (StatusCode::CONFLICT, refusal).into_response();
    }
    let by = serde_json::json!(grant.actor());
    tracing::warn!(%by, "local Operator releases every session");
    if let Err(error) = store.release_every_session(&by).await {
        return (StatusCode::CONFLICT, format!("{error:#}")).into_response();
    }
    session_hold(State(state)).await
}

/// `None` without a Home.
type Transcripts = Option<Arc<TranscriptMoves>>;

async fn transcript_moves(Extension(moves): Extension<Transcripts>) -> Response {
    let Some(moves) = moves else {
        return NO_HOME.into_response();
    };
    match moves.status().await {
        Ok(status) => no_store_json(StatusCode::OK, status),
        Err(error) => (StatusCode::INTERNAL_SERVER_ERROR, format!("{error:#}")).into_response(),
    }
}

/// Begin to move transcripts into the Home ledger or back. Nothing else does.
async fn start_transcript_moves(
    Extension(moves): Extension<Transcripts>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<TranscriptRequest>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(started) = moves.clone() else {
        return NO_HOME.into_response();
    };
    tracing::info!(actor = ?grant.actor(), ?request, "local Operator moves transcripts");
    match started.start(request).await {
        Ok(()) => transcript_moves(Extension(moves)).await,
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

async fn stop_transcript_moves(
    Extension(moves): Extension<Transcripts>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(moves) = &moves {
        moves.stop();
    }
    transcript_moves(Extension(moves)).await
}

/// `None` in a release that does not run the actors of sessions.
type Sessions = Option<Arc<SessionMoves>>;

const NO_ACTORS: (StatusCode, &str) = (
    StatusCode::CONFLICT,
    "this Controller does not run the actors of sessions",
);

async fn session_moves(Extension(moves): Extension<Sessions>) -> Response {
    let Some(moves) = moves else {
        return NO_ACTORS.into_response();
    };
    let mut status = moves.status();
    status["births"] = match moves.births().await {
        Ok(births) => births,
        Err(error) => serde_json::json!({"error": format!("{error:#}")}),
    };
    no_store_json(StatusCode::OK, status)
}

/// Say where new sessions of a Provider begin. Nothing else does.
async fn begin_at_actors(
    Extension(moves): Extension<Sessions>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<Begin>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(of) = &moves else {
        return NO_ACTORS.into_response();
    };
    tracing::info!(actor = ?grant.actor(), ?request, "local Operator says where sessions begin");
    match of.begin_at_actors(&request).await {
        Ok(()) => session_moves(Extension(moves)).await,
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

/// Begin to move sessions to their actors or back. Nothing else does.
async fn start_session_moves(
    Extension(moves): Extension<Sessions>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<SessionRequest>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    let Some(moves) = moves else {
        return NO_ACTORS.into_response();
    };
    tracing::info!(actor = ?grant.actor(), ?request, "local Operator moves sessions");
    match moves.start(request).await {
        Ok(()) => no_store_json(StatusCode::OK, moves.status()),
        Err(error) => (StatusCode::CONFLICT, format!("{error:#}")).into_response(),
    }
}

async fn stop_session_moves(
    Extension(moves): Extension<Sessions>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    if let Some(moves) = &moves {
        moves.stop();
    }
    session_moves(Extension(moves)).await
}

async fn reconcile_install(
    State(state): State<Arc<AppState>>,
    Path((machine, plugin, operation)): Path<(String, String, String)>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    tracing::info!(
        actor = ?approval.actor(),
        %machine,
        %plugin,
        %operation,
        "local Operator requested Plugin installation receipt reconciliation"
    );
    plugin_install::confirmed_reconcile_install(
        Arc::clone(&state.plugins),
        machine,
        plugin,
        operation,
        approval,
    )
    .await
}

async fn reconcile_uninstall(
    State(state): State<Arc<AppState>>,
    Path((machine, plugin, operation)): Path<(String, String, String)>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    plugin_uninstall::confirmed_reconcile_uninstall(
        Arc::clone(&state.plugins),
        machine,
        plugin,
        operation,
        approval,
    )
    .await
}

/// The same preview the browser gets, with the host grant as its actor. It
/// lists the sessions an uninstall would take with it; nothing is removed here.
async fn uninstall_plan(
    State(state): State<Arc<AppState>>,
    Path((machine, plugin)): Path<(String, String)>,
    Extension(grant): Extension<Arc<Grant>>,
) -> Response {
    if !grant.current() {
        return StatusCode::FORBIDDEN.into_response();
    }
    super::preview_machine_plugin_uninstall(
        Arc::clone(&state.plugins),
        machine,
        plugin,
        grant.actor(),
    )
    .await
}

/// Consume a preview this same grant created. The preview's owner, target and
/// expiry are checked by the shared transaction, and a plan with active
/// sessions still requires the explicit second confirmation.
async fn uninstall(
    State(state): State<Arc<AppState>>,
    Path((machine, plugin)): Path<(String, String)>,
    Extension(grant): Extension<Arc<Grant>>,
    Json(request): Json<PluginUninstallRequest>,
) -> Response {
    let approval = match operator_approval::OperatorApproval::capture_host(&state.service_id, grant)
    {
        Ok(approval) => approval,
        Err(status) => return status.into_response(),
    };
    tracing::info!(actor = ?approval.actor(), "local Operator requested Plugin uninstall");
    plugin_uninstall::confirmed_uninstall(
        Arc::clone(&state.plugins),
        machine,
        plugin,
        request,
        approval,
    )
    .await
}

struct OwnerLock(File);

impl Drop for OwnerLock {
    fn drop(&mut self) {
        // A child between fork and exec can retain this open-file description.
        // Closing our descriptor alone would leave its flock held by that child.
        let _ = fs2::FileExt::unlock(&self.0);
    }
}

struct SocketOwner {
    path: PathBuf,
    inode: u64,
    _lock: OwnerLock,
    live: Arc<AtomicBool>,
}

impl Drop for SocketOwner {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        if std::fs::symlink_metadata(&self.path).is_ok_and(|metadata| {
            metadata.file_type().is_socket()
                && metadata.uid() == uid()
                && metadata.ino() == self.inode
        }) {
            let _ = std::fs::remove_file(&self.path);
        }
    }
}

pub struct Server {
    task: Option<tokio::task::JoinHandle<std::io::Result<()>>>,
    stop: Option<tokio::sync::oneshot::Sender<()>>,
    live: Arc<AtomicBool>,
}

pub fn start(
    data_dir: &std::path::Path,
    state: Arc<AppState>,
    domains: Domains,
    (transcripts, actors): (Transcripts, Sessions),
) -> anyhow::Result<Server> {
    let directory = directory(data_dir)?;
    let live = Arc::new(AtomicBool::new(true));
    let (listener, owner) = bind_socket(&directory, Arc::clone(&live))?;
    let boundary = Boundary {
        directory,
        live: Arc::clone(&live),
    };
    let mut shutdown = state.shutdown.clone();
    let app = router(state, domains, (transcripts, actors), boundary);
    let stopping = Arc::clone(&live);
    let (stop, stopped) = tokio::sync::oneshot::channel();
    let task = tokio::spawn(async move {
        let _owner = owner;
        axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
            .with_graceful_shutdown(async move {
                if !*shutdown.borrow() {
                    tokio::select! { _ = shutdown.changed() => {}, _ = stopped => {} }
                }
                stopping.store(false, Ordering::Release);
            })
            .await
    });
    Ok(Server {
        task: Some(task),
        stop: Some(stop),
        live,
    })
}

fn router(
    state: Arc<AppState>,
    domains: Domains,
    (transcripts, actors): (Transcripts, Sessions),
    boundary: Boundary,
) -> Router {
    Router::new()
        .merge(machine_api::owner_command::local_routes())
        .route("/v1/status", get(status))
        .route("/v1/sessions", get(sessions))
        .route(
            "/v1/sessions/{id}/provider-update",
            post(session_provider_update),
        )
        .route(
            "/v1/sessions/{id}/delete-broken",
            post(delete_broken_session),
        )
        .route(
            "/v1/sessions/{id}/held",
            get(held_session).post(settle_held_session),
        )
        .route("/v1/subagents/{id}/end", post(end_subagent))
        .route("/v1/session-hold", get(session_hold).post(release_sessions))
        .route("/v1/execution-sessions", get(execution::recovery::list))
        .route(
            "/v1/execution-sessions/{id}/recover",
            get(execution::recovery::plan).post(execution::recovery::recover),
        )
        .route("/v1/plugins", get(api_plugins))
        .route("/v1/plugins/refresh", post(api_plugin_catalog_refresh))
        .route("/v1/machines", get(api_machines))
        .route("/v1/machines/{id}/plugins", get(api_machine_plugins))
        .route(
            "/v1/machines/{id}/durable-state",
            get(api_machine_durable_state),
        )
        .route("/v1/machines/{id}/refresh", post(api_machine_refresh))
        .route(
            "/v1/machines/{id}/components/reconcile-one",
            post(reconcile_component),
        )
        .route(
            "/v1/machines/{id}/components/update-npm",
            post(update_npm_component),
        )
        .route("/v1/home-domains", get(home_domains))
        .route("/v1/home-domains/{domain}/move", post(move_domain))
        // These two do not check the format: they exist for the time after a
        // restore, when a refusal could leave a person without any choice.
        .route("/v1/home-domains/holds/move", post(settle_holds))
        .route("/v1/home-domains/machines/move", post(settle_machines))
        .route("/v1/deleted-drafts", get(deleted_drafts))
        .route("/v1/deleted-drafts/erase", post(erase_deleted_drafts))
        .route("/v1/transcript-moves", get(transcript_moves))
        .route("/v1/transcript-moves/start", post(start_transcript_moves))
        .route("/v1/transcript-moves/stop", post(stop_transcript_moves))
        .route("/v1/session-moves", get(session_moves))
        .route("/v1/session-moves/start", post(start_session_moves))
        .route("/v1/session-moves/stop", post(stop_session_moves))
        .route("/v1/session-moves/begin", post(begin_at_actors))
        .route("/v1/project-policies", get(projects::policies))
        .route("/v1/project-placements", get(projects::placements))
        .route(
            "/v1/machines/{id}/projects",
            get(projects::list).post(project_request),
        )
        .route(
            "/v1/machines/{id}/project-policy",
            axum::routing::put(project_policy),
        )
        .route("/v1/machines/{id}/plugins/{plugin}/install", post(install))
        .route(
            "/v1/machines/{id}/plugins/{plugin}/uninstall-plan",
            post(uninstall_plan),
        )
        .route(
            "/v1/machines/{id}/plugins/{plugin}/uninstall",
            post(uninstall),
        )
        .route(
            "/v1/machines/{id}/plugins/{plugin}/operations/{operation}/reconcile",
            post(reconcile_install),
        )
        .route("/v1/usage", get(api_usage))
        .route("/v1/usage/executors", get(api_usage_executors))
        .route(
            "/v1/usage/{provider}/executor",
            axum::routing::put(api_usage_executor_update),
        )
        .route(
            "/v1/machines/{id}/plugins/{plugin}/uninstall-operations/{operation}/reconcile",
            post(reconcile_uninstall),
        )
        .merge(
            Router::new()
                .route(
                    "/v1/machines/{id}/plugins/{plugin}/operations",
                    get(plugin_install::api_machine_plugin_install_operations),
                )
                .route(
                    "/v1/machines/{id}/plugins/{plugin}/uninstall-operations",
                    get(plugin_uninstall::api_machine_plugin_operations),
                )
                .with_state(Arc::clone(&state.plugins)),
        )
        .route("/v1/usage/{provider}", post(api_usage_provider_refresh))
        .with_state(state)
        .layer(Extension(domains))
        .layer(Extension(transcripts))
        .layer(Extension(actors))
        .layer(DefaultBodyLimit::max(4096))
        .layer(middleware::from_fn_with_state(boundary, authenticate))
}

fn bind_socket(
    directory: &std::path::Path,
    live: Arc<AtomicBool>,
) -> anyhow::Result<(UnixListener, SocketOwner)> {
    let lock = private_file(&directory.join("owner.lock"), true)?;
    fs2::FileExt::try_lock_exclusive(&lock).context("local Operator endpoint is already owned")?;
    let lock = OwnerLock(lock);
    let path = directory.join(SOCKET_NAME);
    match std::fs::symlink_metadata(&path) {
        Ok(metadata) => {
            anyhow::ensure!(
                metadata.file_type().is_socket() && metadata.uid() == uid(),
                "refusing to remove a foreign local Operator path"
            );
            std::fs::remove_file(&path)?;
        }
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error.into()),
    }
    let listener = UnixListener::bind(&path)?;
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600))?;
    let owner = SocketOwner {
        inode: std::fs::symlink_metadata(&path)?.ino(),
        path,
        _lock: lock,
        live,
    };
    Ok((listener, owner))
}

impl Server {
    pub async fn shutdown(mut self) {
        self.live.store(false, Ordering::Release);
        if let Some(stop) = self.stop.take() {
            let _ = stop.send(());
        }
        let Some(task) = self.task.take() else {
            return;
        };
        match task.await {
            Ok(Ok(())) => {}
            _ => tracing::error!("local Operator listener stopped unexpectedly"),
        }
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.live.store(false, Ordering::Release);
        if let Some(task) = self.task.take() {
            task.abort();
        }
    }
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod component_endpoint_tests {
    use super::*;
    use crate::machine_protocol::{ComponentId, ComponentKind, MachineCommand, MachineEvent};
    use serde_json::{Value, json};
    use std::io::Write as _;

    #[tokio::test]
    async fn unix_component_endpoints_require_host_grant_and_return_controller_receipts() {
        let mut fixture = super::super::peer_notices::tests::fixture().await;
        let root = tempfile::tempdir().unwrap();
        // A fixture manifest only. The actual Machine would independently
        // verify the signed bytes; the test observes the exact typed command.
        let path = root.path().join("desired-components.json");
        std::fs::write(&path, json!([{
            "id":{"kind":"zed_adapter","slot":"fixture"},"version":"1.0.0","generation":"fixture",
            "artifact_url":"https://example.invalid/fixture","digest":"a".repeat(64),"signature":"fixture-signature"
        }]).to_string()).unwrap();
        Arc::get_mut(&mut fixture.state)
            .unwrap()
            .desired_machine_components = Arc::new(
            crate::machine_convergence::DesiredComponentSource::load(Some(&path), 1).unwrap(),
        );
        let state = fixture.state.clone();
        let (tx, mut commands) = mpsc::unbounded_channel();
        let token = state.machine_control.install(
            "ovh".into(),
            "test-epoch".into(),
            false,
            crate::machine_protocol::MACHINE_PROTOCOL_VERSION,
            tx,
        );

        let directory = directory(root.path()).unwrap();
        let socket = directory.join(SOCKET_NAME);
        let listener = UnixListener::bind(&socket).unwrap();
        let app = router(
            state.clone(),
            None,
            (None, None),
            Boundary {
                directory: directory.clone(),
                live: Arc::new(AtomicBool::new(true)),
            },
        );
        let server = tokio::spawn(async move {
            axum::serve(listener, app.into_make_service_with_connect_info::<Peer>())
                .await
                .unwrap();
        });
        let client = reqwest::Client::builder()
            .unix_socket(socket)
            .no_proxy()
            .build()
            .unwrap();
        let request = |verb: &str| {
            client
                .post(format!(
                    "http://localhost/v1/machines/ovh/components/{verb}"
                ))
                .json(&json!({"kind":"zed_adapter","slot":"fixture"}))
        };
        for verb in ["reconcile-one", "update-npm"] {
            assert_eq!(
                request(verb).send().await.unwrap().status(),
                StatusCode::FORBIDDEN
            );
        }
        assert!(commands.try_recv().is_err());
        let grant_file = directory.join("grant.json");
        private_file(&grant_file, true)
            .unwrap()
            .write_all(
                json!({"schema":1,"generation":"a".repeat(64)})
                    .to_string()
                    .as_bytes(),
            )
            .unwrap();
        for verb in ["reconcile-one", "update-npm"] {
            let (response, sent_id) = tokio::join!(request(verb).send(), async {
                let sent = tokio::time::timeout(std::time::Duration::from_secs(5), commands.recv())
                    .await
                    .unwrap()
                    .unwrap();
                let expected = ComponentId {
                    kind: ComponentKind::ZedAdapter,
                    slot: "fixture".into(),
                };
                let request_id = match sent {
                    MachineCommand::Reconcile {
                        request_id,
                        components,
                    } if verb == "reconcile-one" => {
                        assert_eq!(components.len(), 1);
                        assert_eq!(components[0].id, expected);
                        assert_eq!(components[0].digest, "a".repeat(64));
                        request_id
                    }
                    MachineCommand::UpdateNpmComponent {
                        request_id,
                        component,
                    } if verb == "update-npm" => {
                        assert_eq!(component, expected);
                        request_id
                    }
                    other => panic!("unexpected Machine command {other:?}"),
                };
                state.machine_control.record_remote(
                    &token,
                    MachineEvent::CommandResult {
                        busy: None,
                        request_id: request_id.clone(),
                        accepted: true,
                        detail: None,
                    },
                );
                request_id
            });
            let response = response.unwrap();
            assert_eq!(response.status(), StatusCode::OK);
            assert_eq!(
                response.json::<Value>().await.unwrap()["request_id"],
                sent_id
            );
        }
        // Missing signed target must use the existing reconcile-one refusal.
        assert_eq!(
            client
                .post("http://localhost/v1/machines/ovh/components/reconcile-one")
                .json(&json!({"kind":"managed_node"}))
                .send()
                .await
                .unwrap()
                .status(),
            StatusCode::NOT_FOUND
        );
        assert!(commands.try_recv().is_err());
        std::fs::remove_file(grant_file).unwrap();
        assert_eq!(
            request("update-npm").send().await.unwrap().status(),
            StatusCode::FORBIDDEN
        );
        assert!(commands.try_recv().is_err());
        server.abort();
        let _ = server.await;
    }
}
