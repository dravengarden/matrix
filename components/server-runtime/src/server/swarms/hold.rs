//! The coordinator's session is held while its swarm is open.
//!
//! The swarm lives in the actor ledger, so `session_work` learns of it through a
//! lease, as for runs of automations. The workers' sessions are held by their own
//! subagent rows. In doubt the session stays held until the next start.
use serde_json::Value;

use super::state::SwarmState;
use super::{AppState, HomeAdmissionHttpService, Result, SwarmError, load};

const SWARM: &str = "swarm";

/// Before `input` is committed. Returns the swarm it may open or close.
pub(super) async fn before(
    state: &AppState,
    coordinator: &str,
    input: &Value,
) -> Result<Option<String>> {
    if input["type"] == "close" {
        let swarm = load(state, coordinator).await?;
        return Ok(swarm.map(|swarm| swarm.swarm_id));
    }
    // Only an input that can open a swarm names one.
    let (Some(swarm), Some(store)) = (input["swarm_id"].as_str(), &state.store) else {
        return Ok(None);
    };
    match store.take_work_lease(coordinator, SWARM, swarm).await {
        Ok(true) => Ok(Some(swarm.to_owned())),
        Ok(false) => Err(SwarmError::new(
            "session_not_found",
            "the coordinator session is gone, in the Trash, or has moved to the new session \
             store, which cannot open a swarm yet",
        )),
        Err(error) => {
            let error = format!("{error:#}");
            tracing::warn!(error, coordinator, "a swarm cannot hold its session");
            Err(SwarmError::unavailable())
        }
    }
}

/// Let go of `swarm`, unless it is the one that is open now.
pub(super) async fn after(state: &AppState, coordinator: &str, swarm: Option<String>) {
    let (Some(swarm), Some(store)) = (swarm, &state.store) else {
        return;
    };
    let settled = async {
        let open = load(state, coordinator).await;
        let open = open.map_err(|error| anyhow::anyhow!(error.message))?;
        let open = open.filter(SwarmState::active).map(|open| open.swarm_id);
        if let Some(open) = &open {
            // Again, because a retry of the same input can have let go of it.
            store.take_work_lease(coordinator, SWARM, open).await?;
        }
        if open.as_ref() != Some(&swarm) {
            store.end_work_lease(coordinator, SWARM, &swarm).await?;
        }
        anyhow::Ok(())
    };
    if let Err(error) = settled.await {
        let error = format!("{error:#}");
        tracing::warn!(error, coordinator, "the session of a swarm stays held");
    }
}

/// Make the leases match the open swarms, for the start: a crash can leave one
/// behind, and a restored main Store can lack one.
pub(super) async fn correct(
    state: &AppState,
    home: &HomeAdmissionHttpService,
) -> anyhow::Result<()> {
    let (Some(store), Some(ledger)) = (&state.store, home.ledger().await) else {
        return Ok(());
    };
    let open = tokio::task::spawn_blocking(move || {
        ledger.read(|db| {
            let mut rows = db.prepare(
                "SELECT substr(actor, 7), state FROM actors \
                 WHERE actor >= 'swarm:' AND actor < 'swarm;'",
            )?;
            let rows = rows.query_map([], |row| {
                Ok((row.get::<_, String>(0)?, row.get::<_, Vec<u8>>(1)?))
            })?;
            let mut open = Vec::new();
            for row in rows {
                let (coordinator, bytes) = row?;
                let mut actor: Value = serde_json::from_slice(&bytes)?;
                let swarm: Option<SwarmState> = serde_json::from_value(actor["state"].take())?;
                if let Some(swarm) = swarm.filter(SwarmState::active) {
                    open.push((coordinator, swarm.swarm_id));
                }
            }
            Ok(open)
        })
    })
    .await??;
    store.reset_work_leases(SWARM, &open).await
}
