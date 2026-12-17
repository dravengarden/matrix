//! Read live restrictions for one edge of an admitted lineage. Only stable
//! identities are pinned. A revoked authority cannot be recovered from a Card.
use super::*;
use crate::store::policy_profiles::snapshot::Snapshot;

pub(in crate::server) const RESUME_RETRY: &str = "retry";

/// Sticky across both sessions and all ancestors. Only resume_child and
/// dispatch admission can create this inspection, and neither can succeed
/// after a deferral.
#[derive(Default)]
pub(super) struct Resume {
    pub(super) deferred: bool,
    /// A runtime or execution Machine has no connection.
    pub(super) disconnected: bool,
    /// A connected, enrolled runtime may renew lapsed evidence at any time. A
    /// queued prompt waits for that; a managed resume treats it as final once
    /// the first witness answered.
    pub(super) awaits_renewal: bool,
}

pub(super) async fn machine_floors(
    state: &AppState,
    runtime: &str,
    execution: &str,
    mut resume: Option<(&Snapshot, &mut Resume)>,
) -> Result<Vec<Floor>> {
    use crate::machine_protocol::MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION;
    if runtime == "local" || execution == "local" {
        ensure!(
            runtime == "local" && execution == "local",
            "invalid local placement"
        );
        if let Some(local) = store(state)?
            .list_machines()
            .await?
            .into_iter()
            .find(|m| m.id == "local")
        {
            ensure!(
                !local.revoked && local.connection_mode == "local",
                "invalid local machine"
            );
        }
        // The in-process compatibility runtime has no enrolled peer, native
        // binding confirmation protocol, or remote managed resume capability.
        let revision = revision_of(&json!([
            "local",
            std::env::consts::OS,
            std::env::consts::ARCH
        ]))?;
        let mut local = placement("local");
        local.mcp = Some(Vec::new());
        local.denials.insert("managed_resume".into());
        return Ok([
            Input::RuntimeMachine,
            Input::RuntimeCapabilities,
            Input::WorkspaceMachine,
            Input::WorkspaceCapabilities,
        ]
        .into_iter()
        .map(|k| floor(k, "local", revision, local.clone()))
        .collect());
    }
    let machines = store(state)?.list_machines().await?;
    // Validate both enrollments before classifying either connection as transient.
    let enrolled = |id: &str| {
        machines
            .iter()
            .find(|m| m.id == id && !m.revoked)
            .context("machine_unavailable")
    };
    let mut rows = Vec::new();
    for (id, record, kind, capabilities) in [
        (
            runtime,
            enrolled(runtime)?,
            Input::RuntimeMachine,
            Input::RuntimeCapabilities,
        ),
        (
            execution,
            enrolled(execution)?,
            Input::WorkspaceMachine,
            Input::WorkspaceCapabilities,
        ),
    ] {
        let revision = revision_of(&json!([
            record.platform,
            record.architecture,
            record.connection_mode,
            record.fingerprint
        ]))?;
        rows.push(floor(kind, id, revision, placement(runtime)));
        let mut policy = placement(runtime);
        let capabilities_now = state.machine_control.connection_protocol_and_resume(id);
        let revision = if let Some((protocol, managed_resume)) = capabilities_now {
            if protocol < MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION {
                policy.mcp = Some(Vec::new());
            }
            if !managed_resume {
                policy.denials.insert("managed_resume".into());
            }
            u64::from(protocol)
        } else {
            // No live capability can be inferred here. Keep the frozen ceiling
            // while checking independently available denials, then wait.
            let (snapshot, pending) = resume.as_mut().context("machine_disconnected")?;
            pending.deferred = true;
            pending.disconnected = true;
            ensure!(
                snapshot.input_id(capabilities) == Some(id),
                "authority_changed"
            );
            snapshot
                .input_revision(capabilities)
                .context("missing_floor")?
        };
        rows.push(floor(capabilities, id, revision, policy));
    }
    Ok(rows)
}

// Use a safe integer for source formats without a numeric revision.
pub(super) fn revision_of(value: &Value) -> Result<u64> {
    let digest = cowboy::managed_calls::canonical_digest(value);
    let digits = digest.strip_prefix("sha256:").unwrap_or(&digest);
    Ok(u64::from_str_radix(digits.get(..13).context("invalid digest")?, 16)? + 1)
}

pub(super) async fn refresh(
    state: &AppState,
    snapshot: &Snapshot,
    meta: &crate::core::SessionMeta,
    rows: &mut Vec<Floor>,
) -> Result<()> {
    let scope = snapshot.scope();
    if let Some(id) = snapshot.input_id(Input::Route) {
        let route = store(state)?
            .agent_route(&scope.owner, id)
            .await?
            .context("route_missing")?;
        // A mutable route can remove eligibility. Re-selecting a model from
        // the changed route here would silently retarget the running session.
        ensure!(
            snapshot.input_revision(Input::Route) == Some(u64::try_from(route.revision)?)
                && route.agent_ids.contains(&scope.agent),
            "route_revoked"
        );
        rows.push(floor(
            Input::Route,
            id,
            u64::try_from(route.revision)?,
            placement(&scope.placement),
        ));
    }
    for kind in [
        Input::Vendor,
        Input::Identity,
        Input::Credential,
        Input::Grant,
        Input::Caller,
        Input::RuntimeMachine,
        Input::WorkspaceMachine,
        Input::Workspace,
        Input::Runtime,
    ] {
        let live = rows
            .iter()
            .find(|f| f.kind == kind)
            .context("missing_floor")?;
        ensure!(
            snapshot.input_id(kind) == Some(live.id.as_str()),
            "authority_changed"
        );
        if matches!(
            kind,
            Input::Caller | Input::Credential | Input::RuntimeMachine | Input::WorkspaceMachine
        ) {
            ensure!(
                snapshot.input_revision(kind) == Some(live.revision),
                "authority_replaced"
            );
        }
    }
    if snapshot.signed_epoch().is_some() {
        let bindings = mcp_bindings::defaults::bindings_from_session(&state.hub, meta)
            .map_err(anyhow::Error::msg)?;
        rows.push(
            Floor::signed(
                snapshot.signed_epoch().context("missing_epoch")?.to_owned(),
                bindings,
            )
            .map_err(|reason| anyhow::anyhow!("invalid_selection: {reason:?}"))?,
        );
    }
    let tools = agent_tools::effective(state, meta);
    let revision = revision_of(&json!(tools))?;
    let mut overlay = tool_policy(&tools);
    eligibility::qualify(&mut overlay, &meta.provider);
    // A previously accepted partial override stays live under today's ceiling,
    // even if an unrelated floor was tightened after the override was saved.
    overlay.restrict(
        &snapshot
            .enforce(rows.clone())
            .map_err(|r| anyhow::anyhow!("{r:?}"))?,
    );
    rows.push(floor(Input::Session, &meta.id, revision, overlay));
    Ok(())
}

pub(in crate::server) async fn check(state: &AppState, id: &str) -> Result<(), String> {
    Box::pin(super::current(state, id))
        .await
        .map(drop)
        .map_err(|cause| {
            tracing::debug!(depth = cause.chain().count(), "session policy unavailable");
            "session_policy_unavailable".to_string()
        })
}

fn resume_refusal(cause: anyhow::Error) -> &'static str {
    tracing::debug!(
        depth = cause.chain().count(),
        "managed resume policy refused"
    );
    "policy_refused"
}

pub(in crate::server) async fn resume_child(
    state: &AppState,
    record: &crate::managed_calls::lifecycle::Record,
) -> Result<(), &'static str> {
    let parent = &record.placement.parent_session_id;
    let mut pending = Resume::default();
    let parent_policy = Box::pin(super::evaluate(state, parent, Some(&mut pending)))
        .await
        .map_err(resume_refusal)?;
    if let Some(policy) = parent_policy {
        let (Some(info), Some(db)) = (state.hub.session_info(parent), &state.store) else {
            return Err("policy_refused");
        };
        let Ok(Some(request)) = db.managed_call_input(parent, &record.call_id).await else {
            return Err("policy_refused");
        };
        if request.purpose != record.purpose
            || request.digest() != record.request_digest
            || !allows_call(
                &policy,
                &info.meta.provider,
                &record.provider,
                &request,
                &agent_tools::effective(state, &info.meta).calls,
            )
        {
            return Err("policy_refused");
        }
    }
    let child = Box::pin(super::evaluate(
        state,
        &record.child_session_id,
        Some(&mut pending),
    ))
    .await
    .map_err(resume_refusal)?;
    if child.is_some_and(|policy| policy.denials.contains("managed_resume")) {
        return Err("policy_refused");
    }
    if pending.deferred {
        return Err(RESUME_RETRY);
    }
    Ok(())
}
