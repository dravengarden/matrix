//! Explicit, currently unwired entry for the remaining session creators.
//! The caller has already reserved placement and policy. It may prepare the
//! workspace only after finish, never on a replay.
use std::sync::Arc;

use anyhow::{Context as _, Result, ensure};

pub use super::kind::Kind;
use super::{AppState, Birth, New, Place, REASON, write_plan};
use crate::{
    server::{home_domains::HomeDomains, provider_accounts::registration},
    store::{
        experiments::DebugPinRequest,
        session_marks::births::keyed::{Claim, Writer},
    },
};

pub enum Creation {
    /// Complete the caller's settings and pass this to session_births::finish.
    Registered(Birth),
    /// Retry the same creation later. Do not start a worker or send.
    Open,
    /// Use the existing session. No setup or initial prompt is owed.
    Existing,
}

/// Register with the normal account and policy fences. A failure after
/// registration uses Birth's interrupted path, including on cancellation.
///
/// # Errors
/// A refused or uncertain registration must never fall back to the Hub.
pub async fn create(
    state: &Arc<AppState>,
    home: &HomeDomains,
    kind: &Kind,
    mut new: New<'_>,
    scheduling: Option<u64>,
) -> Result<Creation> {
    let registration = new.registration;
    let id = &registration.id;
    ensure!(registration.provider == "codex", "unsupported provider");
    ensure!(
        new.seed.place != Place::Hub && state.hub.every_session_held().is_none(),
        "actor births unavailable"
    );
    let store = state.store.as_ref().context("missing Store")?;
    let source = &state.session_maintenance.births;
    source.check()?;
    ensure!(
        store.beginning_at_actors().await?.contains(&"codex"),
        "births are off"
    );
    let births = source.0.get().context("missing actors")?;
    let (ledger, floor) = home.ledger();
    let writer = Writer::new(ledger, floor.context("missing reader floor")?);
    let key = kind.key()?;
    new.message = format!("initial:{id}");
    let mut plan = write_plan(state, &new).map_err(anyhow::Error::msg)?;
    if let Some(prompt) = &mut plan.prompt {
        // The scratch Hub allocates a fresh queue row on every invocation.
        prompt.id = format!("initial-{id}");
    }
    let facts = kind.facts(registration, &plan)?;
    let claim = writer
        .claim(store, id, &registration.provider, &key, facts, &plan)
        .await?;
    match claim {
        Claim::Existing => return Ok(Creation::Existing),
        Claim::Open => return Ok(Creation::Open),
        Claim::Register => {}
    }
    state.hub.await_birth(id, REASON);
    let birth = Birth {
        state: Arc::clone(state),
        births: Arc::clone(births),
        session: id.clone(),
        plan: Some(plan),
    };
    if let Kind::Experiment {
        experiment, arm, ..
    } = kind
    {
        state.hub.stage_experiment_debug_pin(
            id,
            DebugPinRequest {
                experiment_id: experiment.clone(),
                arm_id: arm.clone(),
            },
        );
    }
    let result = if matches!(kind, Kind::Local { .. }) {
        registration::register_local(&state.accounts, registration.clone()).await
    } else {
        registration::register(&state.accounts, registration.clone(), scheduling).await
    };
    if matches!(kind, Kind::Experiment { .. }) {
        state.hub.clear_experiment_debug_pin(id);
    }
    result.map_err(anyhow::Error::msg)?;
    Ok(Creation::Registered(birth))
}
