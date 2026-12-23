//! Reconcile delivery claimed by a predecessor Controller. The stored text
//! remains useful for exact-suffix stripping, but is never sent by this release.
use super::{AppState, has_legacy_marker};
use crate::core::Hub;
use crate::store::{Store, session_widgets::order::ClearOrder};
use cowboy::sol_delegation_delivery::{self, DeliveryState, LegacySetting};
use serde_json::{Value, json};

const UNAVAILABLE: &str = "Legacy Sol delegation delivery could not be reconciled; retry";

fn read(raw: Option<&Value>) -> Result<DeliveryState, &'static str> {
    raw.map_or(Ok(DeliveryState::default()), |value| {
        serde_json::from_value(value.clone()).map_err(|_| UNAVAILABLE)
    })
}

/// Reconcile a surviving claim, holding Clear ordering through native
/// handoff (or fork preparation). New sessions incur no legacy store I/O.
pub(in crate::server) async fn reconcile(
    state: &AppState,
    id: &str,
) -> Result<Option<ClearOrder>, &'static str> {
    let hub = &state.hub;
    let Some(raw) = hub.setting(&sol_delegation_delivery::key(id)) else {
        return Ok(None);
    };
    if read(Some(&raw))?.claimed.is_none() {
        return Ok(None); // Confirmed or retired: nothing left to reconcile.
    }
    let order = crate::store::session_widgets::order::order_session_clear(id).await;
    reconcile_in(hub, state.store.as_ref(), id).await?;
    Ok(Some(order))
}

async fn reconcile_in(hub: &Hub, store: Option<&Store>, id: &str) -> Result<(), &'static str> {
    let key = sol_delegation_delivery::key(id);
    let expected = hub.setting(&key);
    let mut state = read(expected.as_ref())?;
    if state.claimed.is_some() {
        hub.ensure_resident(id, "delegation_delivery")
            .await
            .map_err(|_| "unavailable")?;
    }
    if state.claimed.is_some()
        && let Some((_, _, history, _)) = hub.hot_events_before(id, u64::MAX)
        && sol_delegation_delivery::confirm_from_history(&mut state, &history)
    {
        persist(hub, store, &key, expected, json!(state)).await?;
    }
    // With no carrying echo/output proof, leave the exact claim intact so
    // recovered prompts can still be stripped and the transition gate survives.
    Ok(())
}

fn project(hub: &Hub, key: &str, expected: Option<&Value>, value: Value) -> bool {
    hub.with_settings_mut(|settings| {
        if settings.get(key).filter(|value| !value.is_null()) != expected {
            return false;
        }
        settings.insert(key.to_owned(), value);
        true
    })
}

/// The Hub's confirmation and reset writes use the FIFO store writer. Flush
/// them before a reconciliation/copy CAS, or an older write could replace it.
async fn persist(
    hub: &Hub,
    store: Option<&Store>,
    key: &str,
    expected: Option<Value>,
    value: Value,
) -> Result<(), &'static str> {
    let store = store.ok_or(UNAVAILABLE)?;
    if hub.has_store_writer() {
        let receipt = match crate::core::settings_keys::session_setting_id(key) {
            Some(session) => hub.store_barrier_for(&[session]),
            None => hub.store_barrier(),
        };
        let receipt = receipt.ok_or(UNAVAILABLE)?;
        if !matches!(
            tokio::time::timeout(std::time::Duration::from_secs(10), receipt).await,
            Ok(Ok(Ok(true)))
        ) {
            return Err(UNAVAILABLE);
        }
    }
    if hub.setting(key) != expected {
        return Err(UNAVAILABLE);
    }
    let durable = store.get_setting(key).await.map_err(|_| UNAVAILABLE)?;
    if durable.as_ref().filter(|value| !value.is_null()) == expected.as_ref()
        && matches!(
            store
                .compare_and_put_setting(key, durable.as_ref(), &value)
                .await,
            Ok(true)
        )
    {
        return project(hub, key, expected.as_ref(), value)
            .then_some(())
            .ok_or(UNAVAILABLE);
    }
    // A lost reply may already have committed this exact transition. Otherwise
    // observe the durable document and let the retained operation retry.
    let durable = store.get_setting(key).await.map_err(|_| UNAVAILABLE)?;
    let committed = durable.as_ref() == Some(&value);
    let projected = project(hub, key, expected.as_ref(), durable.unwrap_or(Value::Null));
    (committed && projected).then_some(()).ok_or(UNAVAILABLE)
}

/// Native forks alone retain legacy context. Reconcile the source before
/// copying the confirmed delivery; an unresolved claim belongs to the source
/// cmid, never the destination. With only a claim as evidence, inherit a
/// transition marker conservatively, without fabricating a confirmation.
/// The destination is still staging, before any dispatch.
pub(in crate::server) async fn copy_for_native_fork(
    state: &AppState,
    source: &str,
    destination: &str,
) -> Result<(), String> {
    let _order = reconcile(state, source).await?;
    let hub = &state.hub;
    let store = state.store.as_ref();
    let source_delivery = read(hub.setting(&sol_delegation_delivery::key(source)).as_ref())?;
    let marker = has_legacy_marker(hub, source)
        || (source_delivery.claimed.is_some() && source_delivery.delivered.is_none());
    if marker {
        inherit_marker(hub, store, destination).await?;
    }
    let key = sol_delegation_delivery::key(destination);
    if source_delivery.delivered.is_some() && hub.setting(&key).is_none() {
        let mut inherited = source_delivery;
        inherited.claimed = None;
        persist(hub, store, &key, None, json!(inherited)).await?;
    }
    Ok(())
}

/// A predecessor may have staged a disabled destination before completing
/// the fork. Its legacy source can still have an unresolved guidance claim.
/// Preserve the old revision and only widen this staging transition marker,
/// never a root session's policy.
async fn inherit_marker(
    hub: &Hub,
    store: Option<&Store>,
    destination: &str,
) -> Result<(), &'static str> {
    let key = sol_delegation_delivery::setting_key(destination);
    let expected = hub.setting(&key);
    let mut current = match expected.clone() {
        None => LegacySetting::default(),
        Some(raw) => LegacySetting::decode(raw).ok_or(UNAVAILABLE)?,
    };
    if !current.enabled {
        current.enabled = true;
        current.revision = current.revision.saturating_add(1);
        persist(hub, store, &key, expected, json!(current)).await?;
    }
    Ok(())
}

#[cfg(test)]
mod tests;
