//! Native session fork: a new session on the source's account, Provider and
//! Machines whose first thread is ACP `session/fork` of the source thread.
//! See `docs/session-fork.md`.
mod admission;
mod btw;
pub use btw::promote_btw;

pub(in crate::server) use self::admission::admit_point;
use self::admission::source_worktree_has_writers;
use super::*;

mod copy_creation;
use crate::core::session_continuation::{COPY, FORK, marked_title};
use crate::core::{ForkPoint, ForkRecord, ForkState, SessionMeta};
use crate::server::session_births::{self, Place, Seed};
use copy_creation::create_duplicate_destination;

/// Providers whose pinned adapter fork was verified end to end.
const FORKABLE_PROVIDERS: [&str; 2] = ["claude-code", "codex"];
const MAX_MESSAGE_ID_BYTES: usize = 256;

/// Typed native-fork failure: `unsupported_fallback` is true ONLY for
/// pre-admission refusals where no destination was created and Linked Fork is a
/// safe substitute. Post-admission failures never set it.
struct ForkFailure {
    message: String,
    unsupported_fallback: bool,
}

impl ForkFailure {
    fn unsupported(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            unsupported_fallback: true,
        }
    }
}

impl From<String> for ForkFailure {
    fn from(message: String) -> Self {
        Self {
            message,
            unsupported_fallback: false,
        }
    }
}

impl From<&str> for ForkFailure {
    fn from(message: &str) -> Self {
        Self {
            message: message.to_owned(),
            unsupported_fallback: false,
        }
    }
}

#[derive(Debug, Deserialize)]
pub struct ForkRequest {
    #[serde(default)]
    pub agent_revision: Option<i64>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub overrides: serde_json::Value,
    pub operation: String,
    /// Provider ID of a turn-final assistant message; omitted forks it all.
    #[serde(default)]
    pub message_id: Option<String>,
    /// Fork from the answer that ended the newest finished turn, which needs
    /// no idle source. Takes the place of `message_id`.
    #[serde(default)]
    pub latest_completed: bool,
    /// With `latest_completed`: an earlier fork to return instead while it
    /// still starts from that same answer, so follow-ups stay in one session.
    #[serde(default)]
    pub reuse: Option<String>,
    /// Live options (model, reasoning, …) the copy uses instead of the
    /// inherited ones; saved before its first launch.
    #[serde(default)]
    pub config: serde_json::Map<String, serde_json::Value>,
}

/// Execution Machine, runtime Machine and project of an admitted session.
pub fn placement(meta: &SessionMeta) -> Result<(String, Option<String>, String), String> {
    let project = meta
        .workspace_id
        .clone()
        .ok_or("This session has no project to fork")?;
    let Some(binding) = &meta.execution_binding else {
        return Ok((meta.machine_id.clone(), None, project));
    };
    if let Some(colocated) = binding.colocated() {
        return Ok((colocated.pending.machine_id, None, project));
    }
    let binding = binding
        .decode()
        .map_err(|_| "Wait until this session's workspace is ready before forking it")?;
    if binding.managed.is_some() {
        return Err("A managed call cannot be forked".into());
    }
    Ok((
        binding.environment.machine_id,
        Some(meta.machine_id.clone()),
        project,
    ))
}

/// A fork still answers for its source while nothing has finished since it
/// was taken. After that its copy of the code and the conversation are behind.
fn reusable_fork(hub: &crate::core::Hub, source: &str, fork: &str, latest: &str) -> bool {
    hub.session_fork(fork).is_some_and(|record| {
        record.source_session_id == source
            && record.message_id.as_deref() == Some(latest)
            && !matches!(record.state, ForkState::Refused | ForkState::Staging)
    }) && hub.session_info(fork).is_some()
        && !hub.session_is_trashed(fork)
}

/// Whether `source`'s native thread can be forked at all.
fn forkable(state: &AppState, source: &SessionMeta) -> Result<(), String> {
    // A native fork reads the source thread from its login's home, and a
    // retired legacy card's login exists nowhere any more.
    if source.provider_account_id.is_default()
        && provider_accounts::retirement::retired(&state.accounts, &source.provider)
    {
        return Err("This conversation ran on a retired legacy default account and cannot be forked; use Continue in new agent on a named account".into());
    }
    if !FORKABLE_PROVIDERS.contains(&source.provider.as_str()) {
        return Err(format!(
            "{} sessions cannot be forked yet; use Continue in new agent",
            source.provider
        ));
    }
    Ok(())
}

fn check_fork_machines(
    state: &AppState,
    machine_id: &str,
    runtime_machine_id: Option<&str>,
) -> Result<(), String> {
    let runtime = runtime_machine_id.unwrap_or(machine_id);
    for machine in [machine_id, runtime] {
        if !state.machine_control.machine_supports(
            machine,
            crate::machine_protocol::NATIVE_FORK_PROTOCOL_VERSION,
        ) {
            return Err(format!(
                "Machine {machine} must be updated before it can fork sessions"
            ));
        }
    }
    Ok(())
}

async fn resolve_latest_completed(
    state: &AppState,
    id: &str,
    generation: Option<u64>,
) -> Result<String, String> {
    if let Some(found) = state.hub.last_completed_answer_id(id) {
        return Ok(found);
    }
    if let Some(store) = state.store.as_ref()
        && let Some(generation) = generation
        && let Ok(Some((mid, _))) = store.latest_turn_completion(id, generation).await
    {
        return Ok(mid);
    }
    Err("Wait for this agent's first answer before forking".into())
}

async fn resolve_native_fork_before_seq(
    state: &AppState,
    id: &str,
    generation: Option<u64>,
    explicit_mid: Option<&str>,
) -> Result<Option<u64>, String> {
    let Some(mid) = explicit_mid else {
        return Ok(None);
    };
    if let Some(seq) = state.hub.fork_turn_before_seq(id, mid) {
        return Ok(Some(seq));
    }
    let Some(store) = state.store.as_ref() else {
        return Err("The selected historical answer is no longer available as a fork point".into());
    };
    if let Some(generation) = generation {
        let found = store
            .turn_completion_before_seq(id, generation, mid)
            .await
            .map_err(|_| "Turn completion storage unavailable; retry shortly".to_owned())?;
        if let Some(seq) = found {
            return Ok(Some(seq));
        }
    }
    let scanned = store
        .find_message_turn_before_seq(id, mid)
        .await
        .map_err(|_| "History storage unavailable while locating fork point".to_owned())?;
    scanned.map(Some).ok_or_else(|| {
        "The selected historical answer is no longer available as a fork point".into()
    })
}

fn fork_setting_key(destination: &str) -> String {
    format!(
        "{}{destination}",
        crate::core::settings_keys::SESSION_FORK_PREFIX
    )
}

fn native_selection(
    source: &SessionMeta,
    machine_id: &str,
    runtime_machine_id: Option<&str>,
    project: &str,
) -> NextAgent {
    NextAgent {
        provider: source.provider.clone(),
        provider_account_id: source.provider_account_id.clone(),
        machine_id: machine_id.to_owned(),
        cwd: project.to_owned(),
        runtime_machine_id: runtime_machine_id.map(str::to_owned),
        preset: None,
        inherit_settings: true,
        config: serde_json::Map::new(),
    }
}

fn destination_matches_native_source(created: &SessionMeta, source: &SessionMeta) -> bool {
    created.provider == source.provider
        && created.provider_account_id == source.provider_account_id
        && created.machine_id == source.machine_id
        && created.provider_auth_generation == source.provider_auth_generation
}

async fn persist_fork_state(
    state: &AppState,
    destination: &str,
    record: &ForkRecord,
    next_state: ForkState,
) -> Result<(), String> {
    let store = state.store.as_ref().ok_or("Fork storage unavailable")?;
    let mut updated = record.clone();
    updated.state = next_state;
    let value = serde_json::to_value(&updated).expect("fork record serializes");
    store
        .put_setting(&fork_setting_key(destination), &value)
        .await
        .map_err(|_| "Fork storage unavailable".to_owned())
}

async fn verify_staging_source_intact(
    state: &AppState,
    id: &str,
    destination: &str,
    record: &ForkRecord,
) -> Result<Option<crate::core::LineageCaptureGuard>, String> {
    let has_edge = match state.store.as_ref() {
        Some(store) => store
            .lineage_edge(destination)
            .await
            .map_err(|error| format!("lineage lookup failed: {error}"))?
            .is_some(),
        None => false,
    };
    let before_seq = record.before_seq.unwrap_or(0);
    // Always pin the source and revalidate native thread + context generation
    // before promoting a staging native fork, even if the display edge already
    // exists, so a Clear or context rollover cannot leave a discarded thread ID.
    let pin_guard = lineage::pin_and_freeze_source(state, id, Some(before_seq))
        .await?
        .1;
    let identity = state.hub.snapshot_native_source_identity(id);
    let epoch_changed = match identity {
        Ok((live_thread, live_gen)) => {
            live_thread != record.source_agent_session_id
                || (record.source_context_generation.is_some()
                    && live_gen != record.source_context_generation)
        }
        Err(_) => true,
    };
    let cleared_prefix = if !has_edge
        && before_seq > 0
        && let Some(store) = state.store.as_ref()
    {
        store
            .latest_context_clear_seq(id)
            .await
            .map_err(|error| format!("clear boundary check failed: {error}"))?
            .is_some_and(|clear_seq| clear_seq >= before_seq)
    } else {
        false
    };
    if epoch_changed || cleared_prefix {
        let _ = persist_fork_state(state, destination, record, ForkState::Refused).await;
        state.hub.refuse_native_fork(destination);
        return Err(
            "Source conversation context changed or cleared before this fork finished setting up; start a new fork"
                .into(),
        );
    }
    Ok(Some(pin_guard))
}

async fn resume_native_fork(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    info: &SessionInfo,
    request: &ForkRequest,
    destination: &str,
    record: &ForkRecord,
) -> Result<(String, bool), ForkFailure> {
    crate::server::agents::policy::check(state, destination).await?;
    if !request.latest_completed && record.message_id != request.message_id {
        return Err("This operation already forked another point".into());
    }
    if record
        .config
        .as_ref()
        .is_some_and(|saved| saved != &request.config)
    {
        return Err("This operation already forked with different options".into());
    }
    if record.state == ForkState::Refused {
        return Err(format!(
            "The new session {destination} could not fork this conversation; delete it and fork again"
        )
        .into());
    }
    if record.state != ForkState::Staging {
        owned(state, &auth.principal, destination)?;
        return Ok((destination.to_owned(), false));
    }
    let target_lock = write_lock(destination);
    let _target_guard = target_lock.lock().await;
    let current = state
        .hub
        .session_fork(destination)
        .unwrap_or_else(|| record.clone());
    if current.state == ForkState::Refused {
        return Err(format!(
            "The new session {destination} could not fork this conversation; delete it and fork again"
        )
        .into());
    }
    if current.state != ForkState::Staging {
        owned(state, &auth.principal, destination)?;
        return Ok((destination.to_owned(), false));
    }
    let _pin_guard = verify_staging_source_intact(state, id, destination, &current).await?;
    let source = info.meta.clone();
    let (machine_id, runtime_machine_id, project) = placement(&source)?;
    let mut selection = native_selection(
        &source,
        &machine_id,
        runtime_machine_id.as_deref(),
        &project,
    );
    selection.preset = current.staged_agent.as_ref().and_then(|a| a.preset.clone());
    let actor = folder_actor(state, &auth.principal);
    if state.hub.session_info(destination).is_none() {
        if state.hub.session_is_trashed(id) {
            return Err("Restore this session from Trash before forking it".into());
        }
        admit_point(&state.hub, info, current.message_id.as_deref())?;
        if source_worktree_has_writers(state, &source).await? {
            return Err(
                "Wait for background writes on the source worktree to finish before forking".into(),
            );
        }
        let create = NewSessionRequest {
            agent_id: current.staged_agent.as_ref().map(|a| a.id.clone()),
            agent_revision: current.staged_agent.as_ref().map(|a| a.revision),
            overrides: current
                .staged_agent
                .as_ref()
                .map(|a| a.overrides.clone())
                .unwrap_or_default(),
            binding: agents::staged_binding(
                state,
                &auth.principal.user_id,
                current.staged_agent.as_ref(),
            )
            .await?,
            provider: source.provider.clone(),
            provider_account_id: Some(source.provider_account_id.clone()),
            machine_id,
            runtime_machine_id,
            cwd: Some(project),
            preset: None,
            sol_delegation: None,
            defer_sol_delegation_snapshot: false,
            folder_id: None,
            system: false,
            origin: SessionOrigin::Web,
            initial_prompt: None,
            context_sources: vec![],
            reserved_id: Some(destination.to_owned()),
            retained_auth_generation: source.provider_auth_generation,
            seed: native_seed(state, auth, &source, &selection, &request.config)?,
        };
        let response = crate::server::agents::policy::CONTINUATION
            .scope(
                id.to_owned(),
                api_new_session(State(state.clone()), Extension(auth.clone()), Json(create)),
            )
            .await;
        if !response.status().is_success() {
            return Err(creation_error(response).await.into());
        }
    }
    session_births::begun(&state.hub, destination).await?;
    let created = owned(state, &auth.principal, destination)?.meta;
    if !destination_matches_native_source(&created, &source) {
        let _ = persist_fork_state(state, destination, &current, ForkState::Refused).await;
        state.hub.refuse_native_fork(destination);
        return Err(format!(
            "The new session {destination} was admitted on another login or Machine and cannot fork this conversation; delete it and retry"
        )
        .into());
    }
    finish_native_fork(
        state,
        id,
        destination,
        &source,
        &created,
        &current,
        &selection,
        &request.config,
        &actor,
        current.before_seq.unwrap_or(0),
        &auth.caller,
    )
    .await?;
    Ok((destination.to_owned(), false))
}

/// What the actor of a native fork begins with.
fn native_seed(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source: &SessionMeta,
    selection: &NextAgent,
    config: &serde_json::Map<String, serde_json::Value>,
) -> Result<Seed, String> {
    Ok(Seed {
        title: Some(marked_title(&source.title, FORK)),
        inherit: Some(Box::new((source.clone(), selection.clone()))),
        preferences: config.clone(),
        by_owner: auth.caller.is_person(),
        drafts: state.hub.drafts_for_fork(&source.id, &auth.caller)?,
        place: Place::Switch,
    })
}

async fn fork_agent(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source: &SessionMeta,
    request: &ForkRequest,
) -> Result<Option<crate::session_context::StagedAgent>, ForkFailure> {
    Ok(if let Some(agent) = &request.agent_id {
        if !request.config.is_empty() || request.reuse.is_some() {
            return Err("invalid_override".into());
        }
        let b = agents::resolve_pinned(
            state,
            &auth.principal.user_id,
            agent,
            request.agent_revision,
            &request.overrides,
            auth.is_person(),
        )
        .await
        .map_err(str::to_owned)?;
        if b.provider != source.provider
            || b.account != source.provider_account_id
            || b.pin.as_ref().is_some_and(|pin| pin != &source.machine_id)
        {
            return Err(ForkFailure::unsupported(
                "Use a linked copy for a different Agent account or Machine",
            ));
        }
        Some(b.staged(agent, request.overrides.clone(), request.agent_revision))
    } else {
        None
    })
}

fn same_fork_agent(
    staged: Option<&crate::session_context::StagedAgent>,
    request: &ForkRequest,
) -> bool {
    staged.map(|a| {
        (
            a.requested_id.as_ref().unwrap_or(&a.id),
            &a.overrides,
            a.requested_revision,
        )
    }) == request
        .agent_id
        .as_ref()
        .map(|id| (id, &request.overrides, request.agent_revision))
}

async fn fork_session(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: String,
    mut request: ForkRequest,
) -> Result<(String, bool), ForkFailure> {
    let lock = write_lock(&id);
    let _guard = lock.lock().await;
    current_authority(&state, &auth)?;
    crate::server::agents::policy::check(&state, &id).await?;
    let info = owned(&state, &auth.principal, &id)?;
    if request.agent_revision.is_some() && request.agent_id.is_none() {
        return Err("agent_conflict".into());
    }
    if !crate::managed_calls::valid_id(&request.operation) {
        return Err("A stable operation id is required".into());
    }
    valid_overrides(
        &request.config,
        matches!(auth.caller, crate::prompt_origin::RequestCaller::Person),
    )?;
    if let Some((destination, record)) = state.hub.fork_by_operation(&id, &request.operation) {
        if !same_fork_agent(record.staged_agent.as_ref(), &request) {
            return Err("agent_conflict".into());
        }
        return resume_native_fork(&state, &auth, &id, &info, &request, &destination, &record)
            .await;
    }
    if state.hub.session_is_trashed(&id) {
        return Err("Restore this session from Trash before forking it".into());
    }
    let source = info.meta.clone();
    let staged_agent = fork_agent(&state, &auth, &source, &request).await?;
    forkable(&state, &source).map_err(ForkFailure::unsupported)?;
    let (source_thread, source_generation) = state
        .hub
        .snapshot_native_source_identity(&id)
        .map_err(ForkFailure::unsupported)?;
    if request.latest_completed {
        let latest = resolve_latest_completed(&state, &id, source_generation).await?;
        if let Some(fork) = request.reuse.as_deref().filter(|fork| {
            reusable_fork(&state.hub, &id, fork, &latest)
                && owned(&state, &auth.principal, fork).is_ok()
        }) {
            return Ok((fork.to_owned(), false));
        }
        request.message_id = Some(latest);
    }
    admit_native_point(&state.hub, &info, request.message_id.as_deref())?;
    if source_worktree_has_writers(&state, &info.meta).await? {
        return Err(
            "Wait for background writes on the source worktree to finish before forking".into(),
        );
    }
    let (machine_id, runtime_machine_id, project) = placement(&source)?;
    check_fork_machines(&state, &machine_id, runtime_machine_id.as_deref())
        .map_err(ForkFailure::unsupported)?;
    let mut selection = native_selection(
        &source,
        &machine_id,
        runtime_machine_id.as_deref(),
        &project,
    );
    selection.preset = staged_agent.as_ref().and_then(|a| a.preset.clone());
    let mut generation = inheritance::target_generation(&state, &auth, &selection).await?;
    if let Some(retained) = source.provider_auth_generation {
        provider_accounts::registration::retain_auth_generation(
            &mut generation,
            &source.provider_account_id,
            retained,
        )
        .map_err(ForkFailure::unsupported)?;
    } else if generation.auth_generation.is_some() {
        return Err(ForkFailure::unsupported(
            provider_accounts::registration::SIGNED_IN_AGAIN,
        ));
    }
    inheritance::preflight(&state, &auth, &source, &selection).await?;
    let actor = folder_actor(&state, &auth.principal);
    state.hub.continuation_folder(&id, &actor)?;

    let explicit_before = resolve_native_fork_before_seq(
        &state,
        &id,
        source_generation,
        request.message_id.as_deref(),
    )
    .await
    .map_err(|msg| {
        if msg.contains("no longer available as a fork point") {
            ForkFailure::unsupported(msg)
        } else {
            ForkFailure::from(msg)
        }
    })?;
    let (before_seq, _pin_guard) =
        lineage::pin_and_freeze_source(&state, &id, explicit_before).await?;
    // Revalidate source thread & generation under the Clear-blocking pin so an
    // interleaved context reset cannot pair an old thread/cutoff with new state.
    if state.hub.snapshot_native_source_identity(&id)? != (source_thread.clone(), source_generation)
    {
        return Err("Source conversation context changed while preparing the fork; retry".into());
    }
    let fresh_info = owned(&state, &auth.principal, &id)?;
    if source_worktree_has_writers(&state, &fresh_info.meta).await? {
        return Err(
            "Wait for background writes on the source worktree to finish before forking".into(),
        );
    }
    admit_point(&state.hub, &fresh_info, request.message_id.as_deref())?;
    let point = request
        .message_id
        .is_none()
        .then(|| state.hub.last_answer_id(&id))
        .flatten();
    let record = ForkRecord {
        staged_agent,
        source_agent_no: (fresh_info.meta.active_agent_no != 1)
            .then_some(fresh_info.meta.active_agent_no),
        source_session_id: id.clone(),
        source_agent_session_id: source_thread,
        message_id: request.message_id.clone(),
        point,
        before_seq: Some(before_seq),
        source_context_generation: source_generation,
        config: Some(request.config.clone()),
        operation: request.operation.clone(),
        state: ForkState::Staging,
    };
    create_and_finish_native_fork(
        &state,
        &auth,
        &id,
        &source,
        &record,
        &selection,
        &request.config,
        &actor,
        before_seq,
    )
    .await
}

fn admit_native_point(
    hub: &crate::core::Hub,
    info: &SessionInfo,
    message_id: Option<&str>,
) -> Result<(), ForkFailure> {
    admit_point(hub, info, message_id).map_err(|msg| {
        if let Some(mid) = message_id
            && matches!(
                hub.fork_point(&info.meta.id, mid),
                ForkPoint::NotTurnFinal | ForkPoint::Missing
            )
        {
            ForkFailure::unsupported(msg)
        } else {
            ForkFailure::from(msg)
        }
    })
}

#[allow(clippy::too_many_arguments)]
async fn create_and_finish_native_fork(
    state: &Arc<AppState>,
    auth: &AuthenticatedProductRequest,
    id: &str,
    source: &SessionMeta,
    record: &ForkRecord,
    selection: &NextAgent,
    overrides: &serde_json::Map<String, serde_json::Value>,
    actor: &crate::session_folders::FolderActor,
    before_seq: u64,
) -> Result<(String, bool), ForkFailure> {
    let destination = state.supervisor.reserve_session_id();
    let target_lock = write_lock(&destination);
    let _target_guard = target_lock.lock().await;
    let store = state.store.as_ref().ok_or("Fork storage unavailable")?;
    let key = fork_setting_key(&destination);
    let value = serde_json::to_value(record).expect("fork record serializes");
    if !store
        .compare_and_put_setting(&key, None, &value)
        .await
        .map_err(|_| "Fork storage unavailable")?
    {
        return Err("Fork storage changed; retry".into());
    }
    state.hub.stage_fork(&destination, record);
    let create = NewSessionRequest {
        agent_id: record.staged_agent.as_ref().map(|a| a.id.clone()),
        agent_revision: record.staged_agent.as_ref().map(|a| a.revision),
        overrides: record
            .staged_agent
            .as_ref()
            .map(|a| a.overrides.clone())
            .unwrap_or_default(),
        binding: agents::staged_binding(
            state,
            &auth.principal.user_id,
            record.staged_agent.as_ref(),
        )
        .await?,
        provider: source.provider.clone(),
        provider_account_id: Some(source.provider_account_id.clone()),
        machine_id: selection.machine_id.clone(),
        runtime_machine_id: selection.runtime_machine_id.clone(),
        cwd: Some(selection.cwd.clone()),
        preset: None,
        sol_delegation: None,
        defer_sol_delegation_snapshot: false,
        folder_id: None,
        system: false,
        origin: SessionOrigin::Web,
        initial_prompt: None,
        context_sources: vec![],
        reserved_id: Some(destination.clone()),
        retained_auth_generation: source.provider_auth_generation,
        seed: native_seed(state, auth, source, selection, overrides)?,
    };
    let response = crate::server::agents::policy::CONTINUATION
        .scope(
            id.to_owned(),
            api_new_session(State(state.clone()), Extension(auth.clone()), Json(create)),
        )
        .await;
    if !response.status().is_success() {
        state.hub.unstage_fork(&destination);
        return Err(creation_error(response).await.into());
    }
    session_births::begun(&state.hub, &destination).await?;
    let created = owned(state, &auth.principal, &destination)?.meta;
    if !destination_matches_native_source(&created, source) {
        let _ = persist_fork_state(state, &destination, record, ForkState::Refused).await;
        state.hub.refuse_native_fork(&destination);
        return Err(format!(
            "The new session {destination} was admitted on another login or Machine and cannot fork this conversation; delete it and retry"
        )
        .into());
    }
    finish_native_fork(
        state,
        id,
        &destination,
        source,
        &created,
        record,
        selection,
        overrides,
        actor,
        before_seq,
        &auth.caller,
    )
    .await?;
    Ok((destination, true))
}

#[allow(clippy::too_many_arguments)]
async fn finish_native_fork(
    state: &AppState,
    id: &str,
    destination: &str,
    source: &SessionMeta,
    created: &SessionMeta,
    record: &ForkRecord,
    selection: &NextAgent,
    overrides: &serde_json::Map<String, serde_json::Value>,
    actor: &crate::session_folders::FolderActor,
    before_seq: u64,
    caller: &crate::prompt_origin::RequestCaller,
) -> Result<(), String> {
    // Clear may discard a staging destination before its first worker.
    // Hold its order until inheritance and activation finish so a retired
    // transition marker can never be reintroduced after that boundary.
    let _clear_order = crate::store::session_widgets::order::order_session_clear(destination).await;
    if !state.hub.native_fork_staging(destination) {
        return Err("The destination's staged native context changed; start a new fork".into());
    }
    ensure_lineage_edge(state, destination, source, "native_fork", before_seq)
        .await
        .map_err(|error| {
            format!(
                "The new session {destination} was created but its lineage could not be saved ({error}); retry with the same operation to finish setup"
            )
        })?;
    state.hub.open_fork(destination, record, &source.title);
    // An actor that has a session before its setup is finished began with the rest.
    if state.hub.is_actor_session(destination) {
        inheritance::settle(state, source, created);
    } else {
        inheritance::apply(state, source, created, selection)?;
        apply_overrides(state, destination, overrides, caller.is_person())?;
        state.hub.copy_drafts_for_fork(id, destination, caller)?;
    }
    super::super::sol_delegation::delivery::copy_for_native_fork(state, id, destination).await?;
    state.hub.place_fork(id, destination, actor)?;
    lineage::flush_store_barrier(state, &[id, destination]).await.map_err(|error| {
        format!(
            "The new session {destination} was created but durable persistence did not finish ({error}); retry with the same operation"
        )
    })?;
    persist_fork_state(state, destination, record, ForkState::Pending).await?;
    state.hub.activate_native_fork(destination);
    Ok(())
}

/// Record a direct lineage edge once; on setup retry keep any already-committed
/// edge/cutoff instead of overwriting it with a newer source state.
async fn ensure_lineage_edge(
    state: &AppState,
    destination: &str,
    source: &SessionMeta,
    kind: &str,
    before_seq: u64,
) -> Result<(), String> {
    if let Some(store) = state.store.as_ref()
        && let Some(existing) = store
            .lineage_edge(destination)
            .await
            .map_err(|error| format!("lineage lookup failed: {error}"))?
    {
        if existing.parent_session_id != source.id {
            return Err("destination already belongs to another lineage".into());
        }
        return Ok(());
    }
    lineage::record_edge(state, destination, source, kind, before_seq, false).await
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct DuplicateRequest {
    #[serde(default)]
    pub agent_revision: Option<i64>,
    #[serde(default)]
    pub agent_id: Option<String>,
    #[serde(default)]
    pub overrides: serde_json::Value,
    /// Stable per distinct request; a retry with it returns the same copy.
    pub operation: String,
    #[serde(default)]
    pub provider: String,
    #[serde(default)]
    pub provider_account_id: crate::provider_account::ProviderAccountId,
    /// A signed preset of the target installation (`provider/preset`).
    #[serde(default)]
    pub preset: Option<String>,
    /// Explicit options for the copy, as the target offers them
    /// (`duplicate/options`); saved before its first launch.
    #[serde(default)]
    pub config: serde_json::Map<String, serde_json::Value>,
    /// Copy compatible settings from the source (default on).
    #[serde(default = "inherit_by_default")]
    pub inherit_settings: bool,
    /// Optional exclusive sequence cutoff (e.g. in-transcript "Fork from here").
    #[serde(default)]
    pub before_seq: Option<u64>,
    /// Whether to branch the new worktree from the source worktree (default on
    /// when the source has a workspace and the Machine supports fork worktrees).
    #[serde(default)]
    pub copy_workspace: Option<bool>,
    /// Whether to copy staged/unstaged/untracked files alongside the source's
    /// committed HEAD. When omitted on a busy source, safely defaults to
    /// committed HEAD only (or conversation-only on older Machines).
    #[serde(default)]
    pub include_uncommitted: Option<bool>,
}

fn inherit_by_default() -> bool {
    true
}

pub(super) fn workspace_fork_protocol(selection: &NextAgent) -> u16 {
    let machine_id = selection.machine_id.as_str();
    let runtime = selection
        .runtime_machine_id
        .as_deref()
        .unwrap_or(machine_id);
    if super::super::colocated_preparation::direct_native(&selection.provider, runtime, machine_id)
    {
        crate::machine_protocol::COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION
    } else {
        crate::machine_protocol::NATIVE_FORK_PROTOCOL_VERSION
    }
}

async fn resolve_duplicate_workspace(
    state: &AppState,
    info: &SessionInfo,
    selection: &NextAgent,
    copy_workspace: Option<bool>,
    include_uncommitted: Option<bool>,
) -> Result<(Option<String>, Option<bool>), String> {
    if copy_workspace == Some(false) {
        return Ok((None, None));
    }
    let colocated = info
        .meta
        .execution_binding
        .as_ref()
        .and_then(|binding| binding.colocated());
    let in_place_shared_root = colocated.as_ref().is_some_and(|binding| {
        binding.mode == crate::execution_environment::ColocatedWorkspaceMode::InPlaceNonGit
    }) || (colocated.is_none()
        && info.meta.agent_session_id.is_some()
        && !info.meta.awaits_workspace_preparation()
        && !state.workspace_preparations.lock().contains(&info.meta.id)
        && info.meta.status != Status::Starting
        && info.meta.workspace_source_path.as_deref() == Some(info.meta.cwd.as_str()));
    if in_place_shared_root {
        return if copy_workspace == Some(true) {
            Err("Cannot fork a worktree from an in-place non-Git workspace".into())
        } else {
            Ok((None, None))
        };
    }
    let machine_id = selection.machine_id.as_str();
    let has_fork_worktree = state
        .machine_control
        .machine_supports(machine_id, workspace_fork_protocol(selection));
    if !has_fork_worktree {
        return if copy_workspace == Some(true) {
            Err(format!(
                "Machine {machine_id} does not support forking worktrees yet"
            ))
        } else {
            Ok((None, None))
        };
    }
    // Only branch from a materialized source worktree; an unmaterialized or
    // still-preparing session cannot serve as a base worktree.
    let materialized = info
        .meta
        .workspace_id
        .as_deref()
        .is_some_and(|w| !w.is_empty())
        && !info.meta.cwd.is_empty()
        && !info.meta.awaits_workspace_preparation()
        && !state.workspace_preparations.lock().contains(&info.meta.id)
        && info.meta.status != Status::Starting
        && (info.meta.workspace_source_path.as_deref() != Some(info.meta.cwd.as_str())
            || info.meta.agent_session_id.is_some());
    if !materialized {
        return if copy_workspace == Some(true) {
            Err("Source worktree is not materialized yet; retry once the session is ready".into())
        } else {
            Ok((None, None))
        };
    }
    let busy = matches!(info.meta.status, Status::Busy | Status::Starting)
        || state.hub.session_has_in_flight_prompt(&info.meta.id)
        || info.queue_count > 0
        || (info.meta.status != Status::Exited && state.hub.worker_pins(&info.meta.id) != Some(0))
        || source_worktree_has_writers(state, &info.meta).await?;
    let supports_head_only = state.machine_control.machine_supports(
        machine_id,
        crate::machine_protocol::FORK_WORKSPACE_MODE_PROTOCOL_VERSION,
    );
    match include_uncommitted {
        Some(true) if busy => Err(
            "Source agent or background work is active; uncheck Copy uncommitted changes to branch from committed HEAD, or wait until idle".into(),
        ),
        Some(false) if !supports_head_only => Err(format!(
            "Machine {machine_id} must be updated before it can fork from committed HEAD without uncommitted changes"
        )),
        Some(false) => Ok((Some(info.meta.id.clone()), Some(false))),
        None if busy && supports_head_only => Ok((Some(info.meta.id.clone()), Some(false))),
        None if busy && copy_workspace == Some(true) => Err(format!(
            "Machine {machine_id} must be updated before it can fork an active session's worktree"
        )),
        None if busy => Ok((None, None)),
        _ => Ok((Some(info.meta.id.clone()), None)),
    }
}

struct DuplicatePlan {
    destination: String,
    before_seq: u64,
    ws_base: Option<String>,
    ws_include_uncommitted: Option<bool>,
    resumed: bool,
}

enum DuplicateLookup {
    AlreadyReady(String),
    Reserved(DuplicatePlan),
    Fresh,
}

fn interpret_existing_duplicate(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    fingerprint: &str,
    receipt: crate::store::DuplicateReceipt,
) -> Result<DuplicateLookup, String> {
    if receipt.fingerprint != fingerprint {
        return Err("This operation already created a different copy".into());
    }
    if receipt.state == "cleared" {
        return Err(
            "The source conversation was cleared before this fork finished setting up; start a new fork"
                .into(),
        );
    }
    if receipt.state == "deleted" {
        return Err("The copy created by this operation was deleted; start a new fork".into());
    }
    if receipt.state == "ready" {
        if let Some(info) = state.hub.session_info(&receipt.destination_session_id) {
            if info.meta.closing {
                return Err(
                    "The copy created by this operation is currently closing; wait a moment and check the session list"
                        .into(),
                );
            }
            owned(state, &auth.principal, &receipt.destination_session_id)?;
            return Ok(DuplicateLookup::AlreadyReady(
                receipt.destination_session_id,
            ));
        }
        return Err("The copy created by this operation was deleted; start a new fork".into());
    }
    Ok(DuplicateLookup::Reserved(DuplicatePlan {
        destination: receipt.destination_session_id,
        before_seq: receipt.before_seq,
        ws_base: receipt.workspace_base,
        ws_include_uncommitted: receipt.workspace_include_uncommitted,
        resumed: true,
    }))
}

async fn lookup_existing_duplicate(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source_id: &str,
    operation: &str,
    fingerprint: &str,
) -> Result<DuplicateLookup, String> {
    let Some(store) = state.store.as_ref() else {
        return Ok(DuplicateLookup::Fresh);
    };
    let Some(receipt) = store
        .duplicate_receipt(&auth.principal.user_id, source_id, operation)
        .await
        .map_err(|_| "Duplicate receipt storage unavailable".to_owned())?
    else {
        return Ok(DuplicateLookup::Fresh);
    };
    interpret_existing_duplicate(state, auth, fingerprint, receipt)
}

async fn reserve_duplicate_operation(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source_id: &str,
    operation: &str,
    fingerprint: &str,
    before_seq: u64,
    workspace: (Option<String>, Option<bool>),
) -> Result<DuplicateLookup, String> {
    let (ws_base, ws_include_uncommitted) = workspace;
    let candidate = state.supervisor.reserve_session_id();
    let Some(store) = state.store.as_ref() else {
        return Ok(DuplicateLookup::Reserved(DuplicatePlan {
            destination: candidate,
            before_seq,
            ws_base,
            ws_include_uncommitted,
            resumed: false,
        }));
    };
    let now = chrono::Utc::now().timestamp_millis();
    let outcome = store
        .reserve_duplicate_receipt(&crate::store::DuplicateReceipt {
            owner_user_id: auth.principal.user_id.clone(),
            source_session_id: source_id.to_owned(),
            operation_id: operation.to_owned(),
            fingerprint: fingerprint.to_owned(),
            destination_session_id: candidate.clone(),
            before_seq,
            workspace_base: ws_base.clone(),
            workspace_include_uncommitted: ws_include_uncommitted,
            state: "reserved".to_owned(),
            created_at_ms: now,
            updated_at_ms: now,
        })
        .await
        .map_err(|_| "Duplicate receipt storage unavailable".to_owned())?;
    match outcome {
        crate::store::ReserveOutcome::Reserved => Ok(DuplicateLookup::Reserved(DuplicatePlan {
            destination: candidate,
            before_seq,
            ws_base,
            ws_include_uncommitted,
            resumed: false,
        })),
        crate::store::ReserveOutcome::Existing(receipt) => {
            interpret_existing_duplicate(state, auth, fingerprint, receipt)
        }
    }
}

async fn verify_duplicate_destination_binding(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    source_id: &str,
    destination: &str,
) -> Result<(), String> {
    let info = owned(state, &auth.principal, destination)?;
    if info.meta.forked_from.as_deref() == Some(source_id) {
        return Ok(());
    }
    if state
        .hub
        .setting(&crate::session_context::key(destination))
        .and_then(|v| serde_json::from_value::<Context>(v).ok())
        .is_some_and(|ctx| {
            ctx.sources.iter().any(|s| s == source_id)
                || ctx.waiting.iter().any(|l| l.session_id == source_id)
        })
    {
        return Ok(());
    }
    if let Some(store) = state.store.as_ref()
        && let Ok(Some(edge)) = store.lineage_edge(destination).await
        && edge.parent_session_id == source_id
    {
        return Ok(());
    }
    Err(format!(
        "Reserved destination {destination} does not belong to this fork operation; start a new fork"
    ))
}

fn duplicate_fingerprint(request: &DuplicateRequest) -> String {
    if let Some(id) = &request.agent_id {
        let mut identity = serde_json::json!({"agent_id":id,"overrides":request.overrides,"config":request.config,"inherit":request.inherit_settings,"before_seq":request.before_seq,"copy_workspace":request.copy_workspace,"include_uncommitted":request.include_uncommitted});
        // Preserve the exact fingerprint of unpinned pre-upgrade receipts.
        if let Some(pin) = request.agent_revision {
            identity["agent_revision"] = pin.into();
        }
        return identity.to_string();
    }
    serde_json::json!({
        "provider": request.provider,
        "account": request.provider_account_id,
        "preset": request.preset,
        "config": request.config,
        "inherit": request.inherit_settings,
        "before_seq": request.before_seq,
        "copy_workspace": request.copy_workspace,
        "include_uncommitted": request.include_uncommitted,
    })
    .to_string()
}

/// A copy on another subscription or Provider (or where a native fork is
/// unavailable): replays ready receipts before source preflight, reserves its
/// durable capture plan before creation, resumes incomplete setup on retry, and
/// waits for durable storage before marking the receipt ready.
async fn duplicate_session(
    state: Arc<AppState>,
    auth: AuthenticatedProductRequest,
    id: String,
    mut request: DuplicateRequest,
) -> Result<String, String> {
    if request.agent_revision.is_some() && request.agent_id.is_none() {
        return Err("agent_conflict".into());
    }
    if !crate::managed_calls::valid_id(&request.operation) {
        return Err("A stable operation id is required".into());
    }
    let lock = write_lock(&id);
    let _guard = lock.lock().await;
    current_authority(&state, &auth)?;
    let info = owned(&state, &auth.principal, &id)?;
    valid_overrides(
        &request.config,
        matches!(auth.caller, crate::prompt_origin::RequestCaller::Person),
    )?;
    let fingerprint = duplicate_fingerprint(&request);
    let existing =
        lookup_existing_duplicate(&state, &auth, &id, &request.operation, &fingerprint).await?;
    let source = info.meta.clone();
    let (machine_id, mut runtime_machine_id, project) = placement(&source)?;
    let admitted = copy_creation::admit_duplicate(&state, &auth, &mut request).await?;
    if let Some(b) = &admitted {
        runtime_machine_id = b.pin.clone().or(runtime_machine_id)
    }
    let selection = NextAgent {
        provider: request.provider.clone(),
        provider_account_id: request.provider_account_id.clone(),
        machine_id: machine_id.clone(),
        cwd: project.clone(),
        runtime_machine_id: runtime_machine_id.clone(),
        preset: request.preset.clone(),
        inherit_settings: request.inherit_settings,
        config: serde_json::Map::new(),
    };
    let actor = folder_actor(&state, &auth.principal);

    let (plan, _pin_guard) = match prepare_duplicate_plan(
        &state,
        &auth,
        &id,
        &info,
        &selection,
        &actor,
        &request,
        &fingerprint,
        existing,
    )
    .await?
    {
        Ok(ready) => return Ok(ready),
        Err(planned) => planned,
    };

    let target_lock = write_lock(&plan.destination);
    let _target_guard = target_lock.lock().await;
    let created = state.hub.session_info(&plan.destination).is_none();
    if created {
        create_duplicate_destination(
            &state,
            &auth,
            &id,
            &source,
            &selection,
            &plan,
            &request,
            admitted,
            machine_id,
            runtime_machine_id,
            project,
        )
        .await?;
    } else {
        verify_duplicate_destination_binding(&state, &auth, &id, &plan.destination).await?;
    }
    session_births::begun(&state.hub, &plan.destination).await?;
    // Then it has the options and drafts, whatever the source did since.
    let began_at_actor = created && state.hub.is_actor_session(&plan.destination);
    ensure_lineage_edge(&state, &plan.destination, &source, "linked_fork", plan.before_seq)
        .await
        .map_err(|error| {
            format!(
                "The copy {} was created but its lineage could not be saved ({error}); retry with the same operation to finish setup",
                plan.destination
            )
        })?;
    state
        .hub
        .set_forked_from(&plan.destination, Some(id.clone()));
    finish_duplicate_session(
        &state,
        &auth,
        &id,
        &plan.destination,
        &selection,
        &request.config,
        &actor,
        began_at_actor,
    )
    .map_err(|error| {
        format!(
            "The copy {} was created but not finished ({error}); retry with the same operation to finish setup",
            plan.destination
        )
    })?;
    lineage::flush_store_barrier(&state, &[&id, &plan.destination]).await.map_err(|error| {
        format!(
            "The copy {} was created but durable persistence did not finish ({error}); retry with the same operation",
            plan.destination
        )
    })?;
    if let Some(store) = state.store.as_ref() {
        let completed = store
            .complete_duplicate_receipt(
                &auth.principal.user_id,
                &id,
                &request.operation,
                chrono::Utc::now().timestamp_millis(),
            )
            .await
            .map_err(|_| {
                "Duplicate receipt completion failed; retry with the same operation".to_owned()
            })?;
        if !completed {
            return Err(
                "The copy created by this operation is no longer available; start a new fork"
                    .into(),
            );
        }
    }
    Ok(plan.destination)
}

#[allow(clippy::too_many_arguments)]
async fn prepare_duplicate_plan(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    id: &str,
    info: &SessionInfo,
    selection: &NextAgent,
    actor: &crate::session_folders::FolderActor,
    request: &DuplicateRequest,
    fingerprint: &str,
    existing: DuplicateLookup,
) -> Result<Result<String, (DuplicatePlan, Option<crate::core::LineageCaptureGuard>)>, String> {
    match existing {
        DuplicateLookup::AlreadyReady(dest) => Ok(Ok(dest)),
        DuplicateLookup::Reserved(plan) => {
            let needs_create = state.hub.session_info(&plan.destination).is_none();
            if needs_create {
                preflight_duplicate_source(state, auth, id, &info.meta, selection, actor).await?;
            }
            let pin = verify_reserved_duplicate_prefix(
                state,
                auth,
                id,
                &request.operation,
                &plan,
                needs_create,
            )
            .await?;
            Ok(Err((plan, pin)))
        }
        DuplicateLookup::Fresh => {
            preflight_duplicate_source(state, auth, id, &info.meta, selection, actor).await?;
            let (ws_base, ws_include_uncommitted) = resolve_duplicate_workspace(
                state,
                info,
                selection,
                request.copy_workspace,
                request.include_uncommitted,
            )
            .await?;
            let (before_seq, pin_guard) =
                lineage::pin_and_freeze_source(state, id, request.before_seq).await?;
            match reserve_duplicate_operation(
                state,
                auth,
                id,
                &request.operation,
                fingerprint,
                before_seq,
                (ws_base, ws_include_uncommitted),
            )
            .await?
            {
                DuplicateLookup::AlreadyReady(dest) => Ok(Ok(dest)),
                DuplicateLookup::Reserved(plan) => Ok(Err((plan, Some(pin_guard)))),
                DuplicateLookup::Fresh => unreachable!(),
            }
        }
    }
}

async fn verify_reserved_duplicate_prefix(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    id: &str,
    operation: &str,
    plan: &DuplicatePlan,
    needs_create: bool,
) -> Result<Option<crate::core::LineageCaptureGuard>, String> {
    let has_edge = match state.store.as_ref() {
        Some(store) => store
            .lineage_edge(&plan.destination)
            .await
            .map_err(|error| format!("lineage lookup failed: {error}"))?
            .is_some(),
        None => false,
    };
    if has_edge || plan.before_seq == 0 {
        return Ok(None);
    }
    let guard = lineage::pin_and_freeze_source(state, id, Some(plan.before_seq))
        .await?
        .1;
    if let Some(store) = state.store.as_ref()
        && store
            .latest_context_clear_seq(id)
            .await
            .map_err(|error| format!("clear boundary check failed: {error}"))?
            .is_some_and(|clear_seq| clear_seq >= plan.before_seq)
    {
        if needs_create {
            let _ = store
                .delete_duplicate_receipt(&auth.principal.user_id, id, operation)
                .await;
        }
        return Err(
            "The source conversation was cleared before this fork finished setting up; start a new fork"
                .into(),
        );
    }
    Ok(Some(guard))
}

async fn preflight_duplicate_source(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    id: &str,
    source: &SessionMeta,
    selection: &NextAgent,
    actor: &crate::session_folders::FolderActor,
) -> Result<(), String> {
    if state.hub.session_is_trashed(id) {
        return Err("Restore this session from Trash before duplicating it".into());
    }
    if state.hub.is_managed_child(id) {
        return Err("A managed call cannot be duplicated".into());
    }
    inheritance::preflight(state, auth, source, selection).await?;
    state.hub.continuation_folder(id, actor)?;
    Ok(())
}

#[allow(clippy::too_many_arguments)]
pub(in crate::server) fn finish_duplicate_session(
    state: &AppState,
    auth: &AuthenticatedProductRequest,
    id: &str,
    destination: &str,
    selection: &NextAgent,
    overrides: &serde_json::Map<String, serde_json::Value>,
    actor: &crate::session_folders::FolderActor,
    began_at_actor: bool,
) -> Result<(), String> {
    current_authority(state, auth)?;
    let source = owned(state, &auth.principal, id)?.meta;
    let created = owned(state, &auth.principal, destination)?.meta;
    if began_at_actor {
        if selection.inherit_settings {
            inheritance::settle(state, &source, &created);
        }
        return state.hub.place_copy(id, destination, actor);
    }
    if selection.inherit_settings {
        inheritance::apply(state, &source, &created, selection)?;
    }
    apply_overrides(
        state,
        destination,
        overrides,
        matches!(auth.caller, crate::prompt_origin::RequestCaller::Person),
    )?;
    if selection.inherit_settings {
        state
            .hub
            .copy_drafts_for_fork(id, destination, &auth.caller)?;
    }
    state.hub.place_copy(id, destination, actor)
}

mod duplicate_options;
pub use duplicate_options::duplicate_options;
#[cfg(test)]
use duplicate_options::{duplicate_options_placement, source_execution_machine};

pub async fn duplicate(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(request): Json<DuplicateRequest>,
) -> Response {
    let response_state = state.clone();
    // A dropped HTTP request does not cancel an admitted creation; the
    // creation-replay layer returns the same copy for a retried key.
    match tokio::spawn(duplicate_session(state, auth, id, request)).await {
        Ok(Ok(session_id)) => {
            let session = response_state
                .hub
                .session_info(&session_id)
                .map(|info| info.meta.for_client());
            (
                StatusCode::CREATED,
                Json(serde_json::json!({"session_id": session_id, "session": session})),
            )
                .into_response()
        }
        Ok(Err(error)) => failure(error),
        Err(_) => {
            failure("Duplicate outcome is unknown; inspect the session list before retrying".into())
        }
    }
}

pub async fn fork(
    State(state): State<Arc<AppState>>,
    Extension(auth): Extension<AuthenticatedProductRequest>,
    Path(id): Path<String>,
    Json(request): Json<ForkRequest>,
) -> Response {
    let response_state = state.clone();
    // A dropped HTTP request does not cancel an admitted creation.
    match tokio::spawn(fork_session(state, auth, id, request)).await {
        Ok(Ok((session_id, created))) => {
            let session = response_state
                .hub
                .session_info(&session_id)
                .map(|info| info.meta.for_client());
            (
                if created {
                    StatusCode::CREATED
                } else {
                    StatusCode::OK
                },
                Json(serde_json::json!({"session_id": session_id, "session": session})),
            )
                .into_response()
        }
        Ok(Err(error)) if error.unsupported_fallback => (
            StatusCode::CONFLICT,
            [("x-cowboy-fork-fallback", "unsupported")],
            Json(serde_json::json!({
                "error": error.message,
                "code": "native_fork_unsupported",
            })),
        )
            .into_response(),
        Ok(Err(error)) => failure(error.message),
        Err(_) => {
            failure("Fork outcome is unknown; inspect the session list before retrying".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::core::{Hub, SessionRegistration};

    fn source(hub: &Hub) -> SessionInfo {
        hub.create_session(SessionRegistration {
            id: "source".to_owned(),
            provider: "claude-code".to_owned(),
            provider_version: String::new(),
            provider_generation_digest: String::new(),
            provider_account_id: crate::provider_account::ProviderAccountId::default(),
            provider_auth_generation: None,
            provider_behavior: None,
            machine_id: "ovh".to_owned(),
            workspace_id: Some("columbus".to_owned()),
            workspace_name: Some("columbus".to_owned()),
            workspace_source_path: Some("/home/draven/columbus".to_owned()),
            execution_binding: None,
            cwd: "/home/draven/columbus".to_owned(),
            title: "Source".to_owned(),
            origin: SessionOrigin::Web,
            system: false,
            owner_user_id: None,
            owner_username: None,
        });
        hub.session_info("source").unwrap()
    }

    #[tokio::test]
    async fn native_replay_keeps_unpinned_alias_distinct_from_execution_id() {
        use crate::server::capability_exposure::test_support::OWNER_ID;
        use serde_json::json;
        let fixture = crate::server::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let (account, alias, _) = agents::tests_support::legacy_variant(state).await.unwrap();
        agents::startup(state).await;
        let mut source = fixture.add("fork-source", "codex", false).await;
        source.provider_account_id = account.parse().unwrap();
        let auth = AuthenticatedProductRequest {
            principal: crate::product_auth::ProductPrincipal {
                user_id: OWNER_ID.into(),
                username: "owner".into(),
                role: crate::admin::AdminRole::Owner,
            },
            caller: crate::prompt_origin::RequestCaller::Person,
            cookie_session: None,
            device_identity: None,
            permissions: None,
        };
        let mut request: ForkRequest =
            serde_json::from_value(json!({"operation":"retry-alias","agent_id":alias})).unwrap();
        let staged = fork_agent(state, &auth, &source, &request)
            .await
            .map_err(|e| e.message)
            .unwrap()
            .unwrap();
        assert_ne!(staged.id, alias);
        let saved = serde_json::to_vec(&staged).unwrap();
        let restored = serde_json::from_slice(&saved).unwrap();
        assert!(same_fork_agent(Some(&restored), &request));
        request.agent_id = Some(staged.id);
        assert!(!same_fork_agent(Some(&restored), &request));
    }

    #[test]
    fn native_replay_requires_the_original_explicit_pin() {
        let mut request: ForkRequest = serde_json::from_value(
            serde_json::json!({"operation":"fork","agent_id":"a","agent_revision":2}),
        )
        .unwrap();
        let mut staged: crate::session_context::StagedAgent = serde_json::from_value(
            serde_json::json!({"id":"a","revision":2,"requested_revision":2,"overrides":null}),
        )
        .unwrap();
        assert!(same_fork_agent(Some(&staged), &request));
        request.agent_revision = Some(3);
        assert!(!same_fork_agent(Some(&staged), &request));
        request.agent_revision = None;
        assert!(!same_fork_agent(Some(&staged), &request));
        staged.requested_revision = None;
        assert!(same_fork_agent(Some(&staged), &request));
        request.agent_revision = Some(2);
        assert!(!same_fork_agent(Some(&staged), &request));
    }

    #[test]
    fn linked_replay_fingerprints_explicit_pins_and_preserves_unpinned_receipts() {
        let mut request: DuplicateRequest =
            serde_json::from_value(serde_json::json!({"operation":"copy","agent_id":"a"})).unwrap();
        let original = duplicate_fingerprint(&request);
        assert_eq!(original,serde_json::json!({"agent_id":"a","overrides":null,"config":{},"inherit":true,"before_seq":null,"copy_workspace":null,"include_uncommitted":null}).to_string());
        request.agent_revision = Some(1);
        let first = duplicate_fingerprint(&request);
        assert_ne!(first, original);
        request.agent_revision = Some(2);
        assert_ne!(duplicate_fingerprint(&request), first);
    }

    #[test]
    fn copy_overrides_are_option_ids_with_scalar_values() {
        let config = |value: serde_json::Value| {
            serde_json::from_value::<serde_json::Map<String, serde_json::Value>>(value).unwrap()
        };
        assert!(
            valid_overrides(
                &config(serde_json::json!({"model": "opus", "fast": true})),
                true
            )
            .is_ok()
        );
        assert!(
            valid_overrides(&config(serde_json::json!({"model": {"nested": 1}})), true).is_err()
        );
        assert!(valid_overrides(&config(serde_json::json!({"": "opus"})), true).is_err());
        let many = (0..33)
            .map(|index| (format!("o{index}"), serde_json::json!("x")))
            .collect();
        assert!(valid_overrides(&many, true).is_err());
    }

    #[test]
    fn a_local_session_forks_onto_its_own_machine_and_project() {
        let hub = Hub::new();
        let info = source(&hub);
        assert_eq!(
            placement(&info.meta),
            Ok(("ovh".to_owned(), None, "columbus".to_owned()))
        );
        let mut detached = info.meta;
        detached.workspace_id = None;
        assert!(placement(&detached).is_err());
    }

    #[test]
    fn finalized_colocated_session_exposes_local_placement_and_pending_waits() {
        let hub = Hub::new();
        let mut meta = source(&hub).meta;
        meta.provider = "antigravity".into();
        meta.machine_id = "hawk".into();
        let pending = serde_json::json!({
            "schema": 1,
            "phase": "colocated_pending_v1",
            "preparation_id": "prep-1",
            "session_id": meta.id,
            "machine_id": "hawk",
            "workspace_id": "columbus",
            "source_path": "/src/columbus",
            "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
        });
        meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            pending.clone(),
        ));
        assert!(placement(&meta).is_err());
        assert!(source_execution_machine(&meta).is_err());

        meta.execution_binding = Some(crate::execution_environment::ExecutionBinding::from_record(
            serde_json::json!({
                "schema": 1,
                "phase": "colocated_v1",
                "pending": pending,
                "workspace": {
                    "id": "columbus",
                    "worktree_id": meta.id,
                    "source_path": "/src/columbus",
                    "cwd": format!("/worktrees/{}", meta.id)
                },
                "worktree_incarnation": "0123456789abcdef0123456789abcdef"
            }),
        ));
        assert_eq!(
            placement(&meta),
            Ok(("hawk".to_owned(), None, "columbus".to_owned()))
        );
        assert_eq!(source_execution_machine(&meta), Ok("hawk".to_owned()));
        assert_eq!(
            duplicate_options_placement(&meta, None, None, Some("columbus")),
            Ok(("hawk".to_owned(), None, "columbus".to_owned()))
        );
    }

    #[tokio::test]
    async fn colocated_duplicate_requires_protocol_69_and_keeps_the_copy_mode() {
        use crate::machine_protocol::{
            ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION, COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION,
        };
        let fixture = super::super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let mut info = source(&state.hub);
        info.meta.machine_id = "hawk".into();
        info.meta.status = Status::Exited;
        info.meta.cwd = "/worktrees/source".into();
        let selection: NextAgent = serde_json::from_value(serde_json::json!({
            "provider": "antigravity", "provider_account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
            "machine_id": "hawk", "cwd": "columbus"
        })).unwrap();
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
        let _older = connect(ANTIGRAVITY_PORTABLE_PROTOCOL_VERSION);
        assert!(
            resolve_duplicate_workspace(state, &info, &selection, Some(true), None)
                .await
                .is_err()
        );
        assert_eq!(
            resolve_duplicate_workspace(state, &info, &selection, None, None)
                .await
                .unwrap(),
            (None, None)
        );
        let _current = connect(COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION);
        assert_eq!(
            resolve_duplicate_workspace(state, &info, &selection, Some(true), None)
                .await
                .unwrap(),
            (Some(info.meta.id.clone()), None)
        );
        assert_eq!(
            resolve_duplicate_workspace(state, &info, &selection, Some(true), Some(false))
                .await
                .unwrap(),
            (Some(info.meta.id.clone()), Some(false))
        );
        info.meta.status = Status::Busy;
        assert!(
            resolve_duplicate_workspace(state, &info, &selection, Some(true), Some(true))
                .await
                .is_err()
        );
        assert_eq!(
            resolve_duplicate_workspace(state, &info, &selection, None, None)
                .await
                .unwrap(),
            (Some(info.meta.id.clone()), Some(false))
        );
        assert_eq!(
            resolve_duplicate_workspace(state, &info, &selection, Some(false), Some(true))
                .await
                .unwrap(),
            (None, None)
        );
    }

    #[tokio::test]
    async fn colocated_in_place_duplicate_only_copies_the_conversation() {
        use crate::execution_environment::{
            ColocatedPendingV1, ColocatedWorkspaceMode, ExecutionBinding, WorkspaceLocation,
        };
        let fixture = super::super::super::peer_notices::tests::fixture().await;
        let state = &fixture.state;
        let mut info = source(&state.hub);
        let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
            "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "prep",
            "session_id": info.meta.id, "machine_id": "hawk", "workspace_id": "columbus",
            "source_path": info.meta.cwd, "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
        }))
        .unwrap();
        let binding = pending
            .finalize_with_mode(
                WorkspaceLocation {
                    id: pending.workspace_id.clone(),
                    worktree_id: pending.session_id.clone(),
                    source_path: pending.source_path.clone(),
                    cwd: pending.source_path.clone(),
                },
                "incarnation".into(),
                ColocatedWorkspaceMode::InPlaceNonGit,
            )
            .unwrap();
        info.meta.machine_id = "hawk".into();
        info.meta.provider = "antigravity".into();
        info.meta.provider_account_id = pending.account_id;
        info.meta.execution_binding = Some(ExecutionBinding::from_record(
            serde_json::to_value(binding).unwrap(),
        ));
        info.meta.status = Status::Exited;
        info.meta.agent_session_id = Some("materialized-thread".into());
        let (tx, _rx) = tokio::sync::mpsc::unbounded_channel();
        state.machine_control.install(
            "hawk".into(),
            "protocol-70".into(),
            true,
            crate::machine_protocol::COLOCATED_IN_PLACE_WORKSPACE_PROTOCOL_VERSION,
            tx,
        );
        let mut selection: NextAgent = serde_json::from_value(serde_json::json!({
            "provider": "antigravity", "provider_account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
            "machine_id": "hawk", "cwd": "columbus"
        })).unwrap();
        assert_eq!(
            placement(&info.meta),
            Ok(("hawk".into(), None, "columbus".into()))
        );
        for provider in ["antigravity", "codex"] {
            selection.provider = provider.into();
            assert_eq!(
                resolve_duplicate_workspace(state, &info, &selection, Some(true), Some(false))
                    .await,
                Err("Cannot fork a worktree from an in-place non-Git workspace".into())
            );
            for copy in [None, Some(false)] {
                assert_eq!(
                    resolve_duplicate_workspace(state, &info, &selection, copy, Some(true)).await,
                    Ok((None, None))
                );
            }
        }

        // An ordinary (non-colocated) session that ran in a shared non-Git root
        // (cwd == workspace_source_path) with a resumable conversation also has
        // no isolated worktree to fork onto a colocated or ordinary target.
        let mut ordinary_in_place = source(&state.hub);
        ordinary_in_place.meta.machine_id = "hawk".into();
        ordinary_in_place.meta.provider = "codex".into();
        ordinary_in_place.meta.execution_binding = None;
        ordinary_in_place.meta.status = Status::Exited;
        ordinary_in_place.meta.agent_session_id = Some("ordinary-non-git-thread".into());
        assert_eq!(
            ordinary_in_place.meta.workspace_source_path.as_deref(),
            Some(ordinary_in_place.meta.cwd.as_str())
        );
        for provider in ["antigravity", "codex"] {
            selection.provider = provider.into();
            assert_eq!(
                resolve_duplicate_workspace(
                    state,
                    &ordinary_in_place,
                    &selection,
                    Some(true),
                    Some(false),
                )
                .await,
                Err("Cannot fork a worktree from an in-place non-Git workspace".into())
            );
            for copy in [None, Some(false)] {
                assert_eq!(
                    resolve_duplicate_workspace(
                        state,
                        &ordinary_in_place,
                        &selection,
                        copy,
                        Some(true),
                    )
                    .await,
                    Ok((None, None))
                );
            }
        }
    }

    #[test]
    fn duplicate_options_placement_prefers_selected_target_machines() {
        let hub = Hub::new();
        let mut meta = source(&hub).meta;
        meta.machine_id = "hawk".into();
        // Omitting target machines keeps the source placement.
        assert_eq!(
            duplicate_options_placement(&meta, None, None, None),
            Ok(("hawk".to_owned(), None, "columbus".to_owned()))
        );
        assert_eq!(
            duplicate_options_placement(&meta, Some(" "), Some(""), Some(" ")),
            Ok(("hawk".to_owned(), None, "columbus".to_owned()))
        );
        // Switching from Hawk local to OVH split execution resolves against OVH.
        assert_eq!(
            duplicate_options_placement(&meta, Some("hawk"), Some("ovh"), Some("columbus")),
            Ok((
                "hawk".to_owned(),
                Some("ovh".to_owned()),
                "columbus".to_owned()
            ))
        );
        // Switching from OVH split execution back to Hawk local clears the source runtime machine.
        meta.machine_id = "ovh".into();
        meta.execution_binding = Some(crate::execution_environment::fixture());
        assert_eq!(
            duplicate_options_placement(&meta, None, None, None),
            Ok((
                "hawk".to_owned(),
                Some("ovh".to_owned()),
                "columbus".to_owned()
            ))
        );
        assert_eq!(
            duplicate_options_placement(&meta, Some("hawk"), None, None),
            Ok(("hawk".to_owned(), None, "columbus".to_owned()))
        );
        assert_eq!(
            duplicate_options_placement(&meta, None, Some("falcon"), None),
            Ok((
                "hawk".to_owned(),
                Some("falcon".to_owned()),
                "columbus".to_owned()
            ))
        );
        // Replacing a session with no registered project previews options once
        // the caller supplies a destination project and Machine.
        meta.workspace_id = None;
        meta.execution_binding = None;
        assert!(duplicate_options_placement(&meta, None, None, None).is_err());
        assert_eq!(
            duplicate_options_placement(&meta, Some("hawk"), Some("ovh"), Some("columbus")),
            Ok((
                "hawk".to_owned(),
                Some("ovh".to_owned()),
                "columbus".to_owned()
            ))
        );
    }

    #[test]
    fn a_fork_is_reused_only_from_the_same_answer_of_its_own_source() {
        let hub = Hub::new();
        source(&hub);
        let fork = |id: &str, source: &str, message: &str, state: ForkState| {
            hub.create_local_session(
                id.to_owned(),
                "claude-code".to_owned(),
                "/tmp".to_owned(),
                "t".to_owned(),
                crate::core::SessionOrigin::Web,
                false,
            );
            hub.stage_fork(
                id,
                &ForkRecord {
                    staged_agent: None,
                    source_agent_no: None,
                    source_session_id: source.to_owned(),
                    source_agent_session_id: "thread".to_owned(),
                    message_id: Some(message.to_owned()),
                    point: None,
                    before_seq: None,
                    source_context_generation: None,
                    config: None,
                    operation: id.to_owned(),
                    state,
                },
            );
        };
        fork("current", "source", "a1", ForkState::Forked);
        fork("refused", "source", "a1", ForkState::Refused);
        fork("foreign", "other", "a1", ForkState::Forked);

        assert!(reusable_fork(&hub, "source", "current", "a1"));
        assert!(!reusable_fork(&hub, "source", "current", "a2"), "behind");
        assert!(!reusable_fork(&hub, "source", "refused", "a1"));
        assert!(!reusable_fork(&hub, "source", "foreign", "a1"));
        assert!(!reusable_fork(&hub, "source", "missing", "a1"));
    }

    #[test]
    fn a_whole_fork_waits_for_an_idle_source_but_a_message_fork_does_not() {
        let hub = Hub::new();
        source(&hub);
        let chunk = |kind: &str, message_id: Option<&str>| {
            hub.push(
                "source",
                crate::agent_model::Event::Update {
                    update: serde_json::json!({
                        "sessionUpdate": kind, "messageId": message_id,
                        "content": {"type": "text", "text": "x"},
                    }),
                },
            );
        };
        chunk("user_message_chunk", None);
        chunk("agent_message_chunk", Some("a1"));
        chunk("user_message_chunk", None);
        hub.set_status("source", Status::Busy, None);
        hub.set_background_tasks("source", 0);
        let info = hub.session_info("source").unwrap();
        assert!(admit_point(&hub, &info, None).is_err());
        assert_eq!(admit_point(&hub, &info, Some("a1")), Ok(()));
        assert!(admit_point(&hub, &info, Some("gone")).is_err());
        assert!(admit_point(&hub, &info, Some("")).is_err());
        hub.set_status("source", Status::Running, None);
        let info = hub.session_info("source").unwrap();
        assert_eq!(admit_point(&hub, &info, None), Ok(()));
    }
}
