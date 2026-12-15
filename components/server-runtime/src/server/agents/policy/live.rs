//! Read live restrictions for one edge of an admitted lineage. Only stable
//! identities are pinned. A revoked authority cannot be recovered from a Card.
use super::*;
use crate::store::policy_profiles::snapshot::Snapshot;

// Only the missing connection of an enrolled, non-revoked Machine is transient.
// Never classify text propagated by another policy source as retryable.
#[derive(Debug)]
struct MachineDisconnected;
impl std::fmt::Display for MachineDisconnected {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("machine_disconnected")
    }
}

pub(in crate::server) const RESUME_RETRY: &str = "retry";
fn resume_error(error: anyhow::Error) -> &'static str {
    if error.is::<MachineDisconnected>() {
        RESUME_RETRY
    } else {
        "policy_refused"
    }
}

pub(super) async fn machine_floors(
    state: &AppState,
    runtime: &str,
    execution: &str,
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
        let protocol = state
            .machine_control
            .connection_protocol(id)
            .context(MachineDisconnected)?
            .1;
        let mut policy = placement(runtime);
        if protocol < MCP_NATIVE_CONFIRMATION_PROTOCOL_VERSION {
            policy.mcp = Some(Vec::new());
        }
        if !state.machine_control.supports_managed_resume(id) {
            policy.denials.insert("managed_resume".into());
        }
        let revision = revision_of(&json!([
            record.platform,
            record.architecture,
            record.connection_mode,
            record.fingerprint
        ]))?;
        rows.push(floor(kind, id, revision, placement(runtime)));
        rows.push(floor(capabilities, id, u64::from(protocol), policy));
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

pub(in crate::server) async fn resume_child(
    state: &AppState,
    record: &crate::managed_calls::lifecycle::Record,
) -> Result<(), &'static str> {
    let parent = &record.placement.parent_session_id;
    let parent_policy = Box::pin(super::current(state, parent))
        .await
        .map_err(resume_error)?;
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
    let child = Box::pin(super::current(state, &record.child_session_id))
        .await
        .map_err(resume_error)?;
    if child.is_some_and(|policy| policy.denials.contains("managed_resume")) {
        return Err("policy_refused");
    }
    Ok(())
}

#[cfg(test)]
#[tokio::test]
async fn resume_retries_only_disconnected_enrolled_machine() -> Result<()> {
    use base64::Engine as _;
    let fixture = peer_notices::tests::fixture().await;
    let state = &fixture.state;
    let db = store(state)?;
    let key = base64::engine::general_purpose::STANDARD.encode([9_u8; 32]);
    let token = db.create_machine_enrollment("hawk", "Hawk", 60).await?;
    db.consume_machine_enrollment(&token, &format!("ssh-ed25519 {key}"), &key)
        .await?;
    let check = || async {
        machine_floors(state, "hawk", "hawk")
            .await
            .map(drop)
            .map_err(resume_error)
    };
    assert_eq!(check().await, Err(RESUME_RETRY));
    assert_eq!(
        machine_floors(state, "hawk", "missing")
            .await
            .map(drop)
            .map_err(resume_error),
        Err("policy_refused")
    );
    db.revoke_machine("hawk").await?;
    assert_eq!(check().await, Err("policy_refused"));
    for reason in [
        "machine_disconnected",
        "missing_floor",
        "session_policy_mismatch",
        "placement_denied",
    ] {
        assert_eq!(resume_error(anyhow::Error::msg(reason)), "policy_refused");
    }
    Ok(())
}
