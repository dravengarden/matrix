use super::*;
use crate::store::{
    policy_profiles::snapshot::Snapshot, session_agents::advance::Target as Destination,
};

pub fn install(state: &Arc<AppState>) {
    let weak = Arc::downgrade(state);
    if let Some(db) = &state.store {
        db.install_advance_policy(Box::new(move |source, target, prior| {
            let state = weak.upgrade();
            Box::pin(async move {
                let state = state.context("controller unavailable")?;
                destination(&state, source, target, prior).await
            })
        }));
    }
}
async fn destination(
    state: &AppState,
    source: Snapshot,
    target: Destination,
    prior: Option<Snapshot>,
) -> Result<Snapshot> {
    let mut scope = source.scope().clone();
    let db = store(state)?;
    let maximum = Box::pin(current(state, &scope.session))
        .await?
        .context("missing source ceiling")?;
    let meta = state
        .hub
        .session_info(&scope.session)
        .context("missing session")?
        .meta;
    let identity = &target.identity;
    scope.agent_no = i32::try_from(identity.agent_no)?;
    if let Some(snapshot) = &prior {
        scope = snapshot.scope().clone();
    } else {
        let backend = legacy_backend(&identity.provider).context("unsupported provider")?;
        let mut candidates = db.agents(&scope.owner).await?.into_iter().filter(|(_, a)| {
            !a.archived
                && a.alias_of.is_none()
                && a.definition.backend_id == backend
                && a.definition.account_id == identity.provider_account_id
        });
        let (id, agent) = candidates.next().context("destination unavailable")?;
        ensure!(candidates.next().is_none(), "ambiguous destination");
        scope.agent = id;
        scope.revision = agent.current_revision;
    }
    let mut rows = inputs(
        state,
        Target {
            owner: &scope.owner,
            agent: &scope.agent,
            revision: scope.revision,
            runtime: &scope.placement,
            execution: source
                .input_id(Input::WorkspaceMachine)
                .context("missing execution placement")?,
            initiated: source.input_id(Input::Trigger) != Some("person"),
            credential: target.auth_generation.map(u64::try_from).transpose()?,
            workspace: meta.workspace_id.as_deref(),
        },
    )
    .await?;
    if let Some(parent) = source.input_id(Input::Parent) {
        rows.push(
            Box::pin(parent_floor(
                state,
                &scope.owner,
                parent,
                1,
                source.input_revision(Input::Parent),
                None,
            ))
            .await?,
        );
    }
    if let Some(snapshot) = prior {
        live::refresh(state, &snapshot, &meta, &mut rows).await?;
        // The plan owns its immutable maximum. Live policy may be narrower
        // (e.g. a new concurrency default) without changing the plan bytes.
        let mut live = snapshot
            .enforce(rows)
            .map_err(|r| anyhow::anyhow!("advance refused: {r:?}"))?;
        live.restrict(&maximum);
        ensure!(
            live.spend_micros.is_none()
                && live.approvals.is_empty()
                && !live.denials.contains("dispatch")
                && live.actions.as_ref().is_none_or(|a| a.contains("dispatch"))
                && live
                    .placements
                    .as_ref()
                    .is_some_and(|p| p.contains(&scope.placement))
                && live.sandboxes.as_ref().is_none_or(|s| !s.is_empty()),
            "destination revoked"
        );
        return Ok(snapshot);
    }
    if let Some(epoch) = source.signed_epoch() {
        rows.push(
            Floor::signed(epoch.to_owned(), maximum.mcp.clone().unwrap_or_default())
                .map_err(|reason| anyhow::anyhow!("invalid signed grants: {reason:?}"))?,
        );
    }
    rows.push(floor(Input::Frozen, &scope.session, 1, maximum));
    db.destination_policy(scope, &rows).await
}
