//! Drives colocated workspace preparation from the durable session intent.

use std::{sync::Arc, time::Duration};

use crate::{
    core::Hub,
    execution_environment::{ColocatedPendingV1, ColocatedWorkspaceMode, ExecutionBinding},
    machine_control::colocated::PrepareError,
    machine_protocol::colocated::{FailureCode, Outcome},
    store::{Store, colocated_binding::ColocatedPreparation},
};
use anyhow::Result;

use super::AppState;

/// Placement is derived from the selected Machines, never from an untrusted
/// mode flag or the presence/absence of an execution descriptor.
pub(super) fn direct_native(provider: &str, runtime: &str, development: &str) -> bool {
    provider == "antigravity" && runtime == development && runtime != "local" && !runtime.is_empty()
}

// The resident-only profile is deliberately absent from the worker wire.
// OVH is the split-only Google runtime in the Stage 1/2 deployment.
fn permits_colocation(machine: &str) -> bool {
    machine != "ovh"
}

/// Scoped-egress Google runtimes on OVH must execute remotely via split
/// execution so project workspaces and tools never enter the WARP netns.
pub(super) fn refuses_colocated_provider(provider: &str, machine: &str) -> bool {
    !permits_colocation(machine) && matches!(provider, "matrix-pi-gemini" | "matrix-pi.google")
}

pub(super) fn requires_split(
    state: &AppState,
    provider: &str,
    machine: &str,
    generation: Option<(&str, &str)>,
) -> bool {
    refuses_colocated_provider(provider, machine)
        || match generation {
            Some((version, digest)) => state
                .provider_catalog
                .package(provider, version, digest)
                .is_some_and(|pkg| pkg.manifest.runtime.execution_required),
            None => state
                .provider_catalog
                .latest_package(provider)
                .is_some_and(|(_, _, pkg)| pkg.manifest.runtime.execution_required),
        }
}

pub(super) fn supports_generation(
    state: &AppState,
    machine: &str,
    version: &str,
    digest: &str,
) -> bool {
    // OVH Google workers require a remote executor. Existing colocated
    // Antigravity sessions cannot resume there after the floor switch.
    permits_colocation(machine)
        && state.machine_control.machine_supports(
            machine,
            crate::machine_protocol::COLOCATED_WORKSPACE_PROTOCOL_VERSION,
        )
        && state
            .provider_catalog
            .package("antigravity", version, digest)
            .is_some_and(|package| {
                crate::execution_environment::supports_direct_native(&package.manifest.runtime)
            })
}

fn new_intent(
    session_id: &str,
    machine_id: &str,
    workspace: &crate::machine_protocol::MachineWorkspace,
    account: &crate::provider_account::ProviderAccountId,
    base_session_id: Option<String>,
    include_uncommitted: Option<bool>,
) -> Result<ExecutionBinding, String> {
    let pending = ColocatedPendingV1 {
        schema: 1,
        phase: crate::execution_environment::COLOCATED_PENDING_PHASE.into(),
        preparation_id: uuid::Uuid::new_v4().to_string(),
        session_id: session_id.into(),
        machine_id: machine_id.into(),
        workspace_id: workspace.id.clone(),
        source_path: workspace.canonical_path.clone(),
        account_id: account.clone(),
        base_session_id,
        include_uncommitted,
    };
    pending.validate()?;
    Ok(ExecutionBinding::from_record(
        serde_json::to_value(pending).map_err(|error| error.to_string())?,
    ))
}

/// Read the saved workspace-copy plan used by continuation and linked-fork
/// creation. Recheck the negotiated protocol even if selection already
/// checked it: the Machine may have reconnected since the plan was saved.
pub(super) fn registration_intent(
    state: &AppState,
    session_id: &str,
    machine_id: &str,
    workspace: &crate::machine_protocol::MachineWorkspace,
    account: &crate::provider_account::ProviderAccountId,
) -> Result<ExecutionBinding, String> {
    let base_session_id = crate::session_context::workspace_base(&state.hub, session_id);
    if base_session_id.is_some()
        && !state.machine_control.machine_supports(
            machine_id,
            crate::machine_protocol::COLOCATED_FORK_WORKSPACE_PROTOCOL_VERSION,
        )
    {
        return Err(format!(
            "Machine {machine_id} must be updated before it can prepare a forked colocated workspace"
        ));
    }
    let include_uncommitted = base_session_id.as_ref().and_then(|_| {
        crate::session_context::workspace_include_uncommitted(&state.hub, session_id)
    });
    new_intent(
        session_id,
        machine_id,
        workspace,
        account,
        base_session_id,
        include_uncommitted,
    )
}

/// Register the stable source path as a durable intent only after the owning
/// Machine has resolved any alias. Never canonicalize a remote Machine path
/// on the Controller. Other Providers keep the ordinary workspace path.
pub(super) async fn registration(
    state: &AppState,
    req: &super::NewSessionRequest,
    session_id: &str,
    mut workspace: crate::machine_protocol::MachineWorkspace,
    account: &crate::provider_account::ProviderAccountId,
    generation: &super::ResolvedProviderGeneration,
    principal: &crate::product_auth::ProductPrincipal,
) -> Result<crate::core::SessionRegistration, String> {
    let binding = if direct_native(&req.provider, &req.machine_id, &req.machine_id) {
        if req.system {
            return Err("colocated_preparation_requires_fresh_interactive_workspace".into());
        }
        if !supports_generation(
            state,
            &req.machine_id,
            &generation.version,
            &generation.digest,
        ) {
            return Err(
                "colocated_admission_unavailable: update the Machine and its Antigravity Provider"
                    .into(),
            );
        }
        let discovered = state
            .machine_control
            .project_request(
                &req.machine_id,
                crate::machine_protocol::projects::Request::Discover {
                    root: workspace.canonical_path.clone(),
                },
            )
            .await?;
        workspace.canonical_path = discovered
            .get("root")
            .and_then(serde_json::Value::as_str)
            .ok_or("Machine returned no canonical source path")?
            .to_owned();
        Some(registration_intent(
            state,
            session_id,
            &req.machine_id,
            &workspace,
            account,
        )?)
    } else {
        None
    };
    state.supervisor.prepare_session_on_with_id(
        session_id,
        &req.provider,
        Some(workspace.canonical_path.clone()),
        req.origin,
        req.system,
        crate::supervisor::SessionPlacement {
            machine_id: &req.machine_id,
            workspace: Some(&workspace),
            execution_binding: binding.as_ref(),
        },
        crate::supervisor::ProviderGeneration {
            account_id: Some(account),
            version: &generation.version,
            digest: &generation.digest,
            auth_generation: generation.auth_generation,
            behavior: Some(&generation.behavior),
        },
        super::product_session_owner(
            state.product_auth_enabled || req.binding.is_some(),
            principal,
        ),
    )
}

pub fn start_recovery(state: &Arc<AppState>) {
    recover(state, None);
}

pub(super) fn recover(state: &Arc<AppState>, machine_id: Option<String>) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = scan(&state, machine_id.as_deref()).await {
            tracing::warn!(%error, ?machine_id, "cannot scan for colocated preparations");
        }
    });
}

async fn scan(state: &Arc<AppState>, machine_id: Option<&str>) -> Result<()> {
    let Some(store) = &state.store else {
        return Ok(());
    };
    let mut after = None;
    loop {
        let page = store
            .pending_colocated_sessions(machine_id, after.as_deref(), 32)
            .await?;
        for id in &page {
            if let Some(pending) = pending(&state.hub, id)
                && state
                    .machine_control
                    .connection_age(&pending.machine_id)
                    .is_some()
            {
                schedule(state, pending);
            }
        }
        let Some(last) = page.into_iter().last() else {
            return Ok(());
        };
        after = Some(last);
    }
}

pub(super) fn pending(hub: &Hub, session_id: &str) -> Option<ColocatedPendingV1> {
    hub.session_info(session_id)?
        .meta
        .execution_binding?
        .colocated_pending()
}

pub(super) fn schedule(state: &Arc<AppState>, pending: ColocatedPendingV1) {
    let state = state.clone();
    tokio::spawn(async move {
        if let Err(error) = drive(&state, pending).await {
            tracing::warn!(%error, "colocated preparation could not proceed");
        }
    });
}

pub(super) async fn resume_restored(state: &AppState, session_id: &str) -> Result<()> {
    if let Some(pending) = pending(&state.hub, session_id) {
        drive(state, pending).await?;
    }
    Ok(())
}

pub(super) async fn retry(state: &Arc<AppState>, session_id: &str) -> Result<(), String> {
    if let Some(pending) = retry_target(&state.hub, session_id)
        && let Some(store) = &state.store
    {
        // A terminal driver can still be unwinding after persisting failure.
        while state.workspace_preparations.lock().contains(session_id) {
            let (current, _) = store
                .inspect_colocated_preparation(&pending)
                .await
                .map_err(|error| error.to_string())?;
            if current != ColocatedPreparation::Failed {
                return Ok(());
            }
            tokio::time::sleep(Duration::from_millis(10)).await;
        }
        store
            .clear_colocated_failure(&pending)
            .await
            .map_err(|error| error.to_string())?;
        schedule(state, pending);
    }
    Ok(())
}

fn retry_target(hub: &Hub, session: &str) -> Option<ColocatedPendingV1> {
    if hub.session_is_trashed(session)
        || hub.is_managed_child(session)
        || hub.is_orchestrated_child(session)
    {
        return None;
    }
    pending(hub, session)
}

/// Called only after synchronous input admission, while the Provider fence is held.
pub(super) fn retry_admitted(state: &Arc<AppState>, session: &str) {
    if retry_target(&state.hub, session).is_none() {
        return;
    }
    let state = state.clone();
    let session = session.to_owned();
    tokio::spawn(async move {
        if let Err(error) = retry(&state, &session).await {
            state.hub.broadcast_error(Some(session), error);
        }
    });
}

pub(super) fn retry_prompt_admitted(
    state: &Arc<AppState>,
    session: &str,
    text: &str,
    content: &[serde_json::Value],
) {
    if retry_prompt_allowed(&state.hub, session, text, content) {
        retry_admitted(state, session);
    }
}

fn retry_prompt_allowed(
    hub: &Hub,
    session: &str,
    text: &str,
    content: &[serde_json::Value],
) -> bool {
    retry_target(hub, session).is_some()
        && super::client_commands::build_prompt_blocks(text, content).is_some()
}

// Send-now does not otherwise take the runtime fence at this call site.
pub(super) fn retry_queued_admitted(state: &Arc<AppState>, session: &str) {
    if pending(&state.hub, session).is_none() {
        return;
    }
    let key = super::provider_fence_key_for_session(&state.hub, session);
    let fences = state.plugin_lifecycle_fences.read();
    if key
        .as_ref()
        .and_then(|key| fences.get(key))
        .copied()
        .and_then(super::provider_fence_refusal)
        .is_none()
    {
        retry_admitted(state, session);
    }
}

struct DriverGuard<'a> {
    set: &'a parking_lot::Mutex<std::collections::HashSet<String>>,
    session: &'a str,
}

impl<'a> DriverGuard<'a> {
    fn acquire(
        set: &'a parking_lot::Mutex<std::collections::HashSet<String>>,
        session: &'a str,
    ) -> Option<Self> {
        set.lock()
            .insert(session.to_owned())
            .then(|| Self { set, session })
    }
}

impl Drop for DriverGuard<'_> {
    fn drop(&mut self) {
        self.set.lock().remove(self.session);
    }
}

async fn drive(state: &AppState, pending: ColocatedPendingV1) -> Result<()> {
    let Some(store) = &state.store else {
        return Ok(());
    };
    state
        .hub
        .ensure_resident(&pending.session_id, "colocated_preparation")
        .await?;
    let Some(_guard) = DriverGuard::acquire(&state.workspace_preparations, &pending.session_id)
    else {
        return Ok(());
    };
    let mut shutdown = state.shutdown.clone();
    loop {
        match advance(state, store, &pending).await {
            Ok(true) => return Ok(()),
            Ok(false) => {}
            Err(error) => {
                tracing::warn!(session_id = %pending.session_id, %error, "colocated preparation result is unconfirmed");
            }
        }
        // Always re-read the durable row after an uncertain reply or commit,
        // before retrying the same Machine request.
        tokio::select! {
            () = tokio::time::sleep(Duration::from_secs(2)) => {}
            _ = shutdown.changed() => return Ok(()),
        }
    }
}

async fn finish_prepared(
    store: &Store,
    pending: &ColocatedPendingV1,
    request_id: &str,
    generation: &crate::store::colocated_binding::ColocatedGeneration,
    workspace: crate::execution_environment::WorkspaceLocation,
    worktree_incarnation: String,
    mode: ColocatedWorkspaceMode,
) -> Result<ColocatedPreparation> {
    match pending.finalize_with_mode(workspace, worktree_incarnation, mode) {
        Ok(binding) => {
            store
                .prepare_colocated_binding(pending, Some((&binding, generation)))
                .await
        }
        Err(error) => {
            tracing::warn!(%error, "invalid colocated preparation reply");
            store
                .set_colocated_failure(pending, request_id, FailureCode::WorktreeConflict)
                .await?;
            store.prepare_colocated_binding(pending, None).await
        }
    }
}

async fn advance(state: &AppState, store: &Store, pending: &ColocatedPendingV1) -> Result<bool> {
    use ColocatedPreparation::*;
    let (outcome, request_id) = store.inspect_colocated_preparation(pending).await?;
    let outcome = match outcome {
        Pending(generation) => {
            match state
                .machine_control
                .prepare_colocated_workspace(&request_id, pending)
                .await
            {
                Ok(Outcome::Prepared {
                    workspace,
                    worktree_incarnation,
                    mode,
                }) => {
                    finish_prepared(
                        store,
                        pending,
                        &request_id,
                        &generation,
                        workspace,
                        worktree_incarnation,
                        mode,
                    )
                    .await?
                }
                Ok(Outcome::Refused { code }) => {
                    store
                        .set_colocated_failure(pending, &request_id, code.into())
                        .await?;
                    store.prepare_colocated_binding(pending, None).await?
                }
                Err(PrepareError::CapabilityUnavailable) => {
                    store
                        .set_colocated_failure(
                            pending,
                            &request_id,
                            FailureCode::CapabilityUnavailable,
                        )
                        .await?;
                    store.prepare_colocated_binding(pending, None).await?
                }
                Err(PrepareError::Disconnected) => return Ok(true),
                Err(PrepareError::Uncertain) => return Ok(false),
            }
        }
        current => current,
    };
    match outcome {
        Finalized(binding) | Superseded(binding) => {
            let closures = state.execution_closures.lock();
            if !closures.contains_key(&pending.session_id)
                && !state.hub.session_is_trashed(&pending.session_id)
                && self::pending(&state.hub, &pending.session_id).as_ref() == Some(pending)
            {
                state
                    .supervisor
                    .finish_session_preparation(&pending.session_id, |hub| {
                        hub.publish_colocated_workspace(&binding)
                    })
                    .map_err(anyhow::Error::msg)?;
            }
        }
        GenerationChanged => {
            store
                .set_colocated_failure(pending, &request_id, FailureCode::GenerationChanged)
                .await?;
            return Ok(false);
        }
        Failed => {
            let closures = state.execution_closures.lock();
            if !closures.contains_key(&pending.session_id)
                && !state.hub.session_is_trashed(&pending.session_id)
                && self::pending(&state.hub, &pending.session_id).as_ref() == Some(pending)
            {
                super::session_maintenance::clear_wait(&state.hub, &pending.session_id);
                state.hub.set_status(&pending.session_id, crate::agent_model::Status::Crashed,
                    Some("Colocated workspace preparation failed; Retry, Reload or Send to try again.".into()));
            }
        }
        Pending(_) => return Ok(false),
        Trashed | Gone | Conflict => {}
    }
    Ok(true)
}

#[cfg(test)]
#[test]
fn colocated_driver_guard_excludes_duplicate_and_releases_on_drop() {
    let set = Default::default();
    let guard = DriverGuard::acquire(&set, "a").unwrap();
    assert!(DriverGuard::acquire(&set, "a").is_none());
    assert!(DriverGuard::acquire(&set, "a").is_none());
    assert!(DriverGuard::acquire(&set, "b").is_some());
    drop(guard);
    assert!(DriverGuard::acquire(&set, "a").is_some());
}

#[cfg(test)]
async fn check_colocated_reply(cwd: &str, mode: ColocatedWorkspaceMode, valid: bool) {
    let temp = tempfile::tempdir().unwrap();
    let url = format!("sqlite://{}", temp.path().join("store.db").display());
    let store = Store::connect(&url, temp.path().join("artifacts"))
        .await
        .unwrap();
    store.migrate().await.unwrap();
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "first",
        "session_id": "session", "machine_id": "hawk", "workspace_id": "repo",
        "source_path": "/src/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
    }))
    .unwrap();
    let meta = serde_json::from_value(serde_json::json!({
        "id": pending.session_id, "provider": "antigravity", "machine_id": pending.machine_id,
        "workspace_id": pending.workspace_id, "workspace_source_path": pending.source_path,
        "provider_account_id": pending.account_id, "provider_auth_generation": 1,
        "provider_generation_digest": "digest", "cwd": pending.source_path,
        "title": "test", "origin": "web", "status": "exited", "execution_binding": pending
    }))
    .unwrap();
    store.insert_session(&meta).await.unwrap();
    let (ColocatedPreparation::Pending(generation), request) =
        store.inspect_colocated_preparation(&pending).await.unwrap()
    else {
        panic!("expected pending");
    };
    let workspace = crate::execution_environment::WorkspaceLocation {
        id: pending.workspace_id.clone(),
        worktree_id: pending.session_id.clone(),
        source_path: pending.source_path.clone(),
        cwd: cwd.into(),
    };
    let expected = if valid {
        ColocatedPreparation::Finalized(Box::new(
            pending
                .finalize_with_mode(workspace.clone(), "incarnation".into(), mode)
                .unwrap(),
        ))
    } else {
        ColocatedPreparation::Failed
    };
    assert_eq!(
        finish_prepared(
            &store,
            &pending,
            &request,
            &generation,
            workspace,
            "incarnation".into(),
            mode,
        )
        .await
        .unwrap(),
        expected
    );
    assert_eq!(
        store
            .inspect_colocated_preparation(&pending)
            .await
            .unwrap()
            .0,
        expected
    );
}

#[cfg(test)]
#[tokio::test]
async fn colocated_invalid_prepared_reply_is_terminal() {
    check_colocated_reply("/src/repo", ColocatedWorkspaceMode::Worktree, false).await;
    check_colocated_reply(
        "/worktrees/session",
        ColocatedWorkspaceMode::InPlaceNonGit,
        false,
    )
    .await;
}

#[cfg(test)]
#[tokio::test]
async fn colocated_in_place_prepared_reply_finalizes_at_the_source_path() {
    check_colocated_reply("/src/repo", ColocatedWorkspaceMode::InPlaceNonGit, true).await;
}

#[cfg(test)]
#[test]
fn colocated_rejected_prompt_cannot_schedule_retry() {
    let hub = Hub::new();
    let mut meta: crate::core::SessionMeta = serde_json::from_value(serde_json::json!({
        "id": "pending", "provider": "antigravity", "machine_id": "hawk",
        "cwd": "/src/repo", "title": "test", "origin": "web", "status": "exited",
        "execution_binding": {
            "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "first",
            "session_id": "pending", "machine_id": "hawk", "workspace_id": "repo",
            "source_path": "/src/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e"
        }
    }))
    .unwrap();
    assert!(hub.project_persisted_session(meta.clone()));
    assert!(!retry_prompt_allowed(&hub, "pending", "", &[]));
    assert!(!retry_prompt_allowed(
        &hub,
        "pending",
        "",
        &[serde_json::Value::Null]
    ));
    assert!(retry_prompt_allowed(&hub, "pending", "hello", &[]));

    let trashed = Hub::new();
    meta.trashed_at_ms = Some(1);
    assert!(trashed.project_persisted_session(meta));
    assert!(retry_target(&trashed, "pending").is_none());
    assert!(!retry_prompt_allowed(&trashed, "pending", "hello", &[]));
}

#[cfg(test)]
#[test]
fn colocated_registration_uses_only_equal_antigravity_machines() {
    assert!(permits_colocation("hawk"));
    assert!(permits_colocation("falcon"));
    assert!(!permits_colocation("ovh"));
    assert!(refuses_colocated_provider("matrix-pi-gemini", "ovh"));
    assert!(refuses_colocated_provider("matrix-pi.google", "ovh"));
    assert!(!refuses_colocated_provider("matrix-pi-gemini", "hawk"));
    assert!(!refuses_colocated_provider("matrix-pi-gemini", "falcon"));
    assert!(!refuses_colocated_provider("codex", "ovh"));
    assert!(direct_native("antigravity", "hawk", "hawk"));
    assert!(!direct_native("antigravity", "ovh", "hawk"));
    assert!(!direct_native("claude-code", "hawk", "hawk"));
    assert!(!direct_native("codex", "hawk", "hawk"));
    assert!(!direct_native("antigravity", "local", "local"));
    let account =
        serde_json::from_value(serde_json::json!("86d71674-0063-4bb1-ada9-396e0c55bc7e")).unwrap();
    let workspace = crate::machine_protocol::MachineWorkspace {
        id: "repo".into(),
        display_name: "repo".into(),
        canonical_path: "/real/repo".into(),
    };
    let binding = new_intent("session", "hawk", &workspace, &account, None, None).unwrap();
    let pending = binding.colocated_pending().expect("durable pending intent");
    assert_eq!(pending.source_path, "/real/repo");
    assert_eq!(pending.machine_id, "hawk");
    assert_eq!(pending.account_id, account);
    assert_eq!(pending.session_id, "session");
    assert_eq!(pending.base_session_id, None);
    assert_eq!(pending.include_uncommitted, None);
    assert!(binding.colocated().is_none());
    let forked = new_intent(
        "session",
        "hawk",
        &workspace,
        &account,
        Some("source-session".into()),
        Some(false),
    )
    .unwrap();
    let forked_pending = forked.colocated_pending().expect("forked pending intent");
    assert_eq!(
        forked_pending.base_session_id.as_deref(),
        Some("source-session")
    );
    assert_eq!(forked_pending.include_uncommitted, Some(false));
    assert!(
        new_intent(
            "session",
            "hawk",
            &workspace,
            &Default::default(),
            None,
            None
        )
        .is_err()
    );
    assert!(
        new_intent(
            "session",
            "hawk",
            &workspace,
            &account,
            Some("session".into()),
            None,
        )
        .is_err()
    );
    assert!(new_intent("session", "hawk", &workspace, &account, None, Some(false)).is_err());
}

#[cfg(test)]
#[test]
fn colocated_account_rebind_keeps_marker_identity() {
    let pending: ColocatedPendingV1 = serde_json::from_value(serde_json::json!({
        "schema": 1, "phase": "colocated_pending_v1", "preparation_id": "first",
        "session_id": "session", "machine_id": "hawk", "workspace_id": "repo",
        "source_path": "/src/repo", "account_id": "86d71674-0063-4bb1-ada9-396e0c55bc7e",
        "base_session_id": "seed", "include_uncommitted": true
    }))
    .unwrap();
    let original = pending
        .finalize(
            crate::execution_environment::WorkspaceLocation {
                id: "repo".into(),
                worktree_id: "session".into(),
                source_path: "/src/repo".into(),
                cwd: "/worktrees/session".into(),
            },
            "incarnation".into(),
        )
        .unwrap();
    let target = "d7607d77-2c50-4d28-aaab-53cf0d9aa296".parse().unwrap();
    let rebound = original.rebind_account(&target).unwrap();
    assert!(rebound.accepts_launch("antigravity", "session", &target, "/worktrees/session"));
    assert!(!original.accepts_launch("antigravity", "session", &target, "/worktrees/session"));
    let mut expected = original.clone();
    expected.pending.account_id = target;
    assert_eq!(rebound, expected);
    assert!(rebound.rebind_account(&Default::default()).is_err());
}
