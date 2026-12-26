use super::{AppState, Store, machine_handshake};

/// The floor records a peer ID without specifying which registry owns it.
/// Inspect the Machine under its registration lock, including revoked rows.
async fn fence_machine(store: &Store, id: &str, publish: &mut bool) -> anyhow::Result<bool> {
    if id == "local" {
        return Ok(true);
    }
    let Some(row) = store
        .list_machines()
        .await?
        .into_iter()
        .find(|row| row.id == id)
    else {
        return Ok(false);
    };
    if !row.revoked {
        store.revoke_machine(id).await?;
        *publish = true;
    }
    Ok(true)
}

async fn persist(state: &AppState, id: &str, publish: &mut bool) -> anyhow::Result<()> {
    let Some(store) = &state.store else {
        anyhow::bail!("peer revocation requires storage");
    };
    // Attempt both even if one fails. A failure leaves the floor pending.
    let machine = fence_machine(store, id, publish).await;
    let changed = store
        .revoke_user_device(id, chrono::Utc::now().timestamp_millis())
        .await?;
    let device = changed == 1 || store.user_device_revocation_confirmed(id).await?;
    anyhow::ensure!(machine? || device, "no record confirms peer revocation");
    Ok(())
}

pub(super) async fn fence_revoked_peers(
    state: &AppState,
    revoked: &[String],
) -> anyhow::Result<()> {
    let mut publish = false;
    let mut failure = None;
    for id in revoked {
        let reg_guard = machine_handshake::machine_registration_lock(id).await;
        if let Err(error) = persist(state, id, &mut publish).await {
            tracing::error!(%error, peer = ?id, "Home peer revocation failed");
            failure.get_or_insert(error);
        }
        // Even on storage failure, evict all live bindings and keep trying
        // the rest of the batch. The HTTP host retains unacknowledged IDs.
        state.machine_control.disconnect(id);
        state.runtime_router.remove(id);
        state.component_convergence.forget(id);
        state.device_access.revoke_device(id);
        drop(reg_guard);
    }
    if publish {
        state.machine_snapshots.publish().await;
    }
    failure.map_or(Ok(()), Err)
}
