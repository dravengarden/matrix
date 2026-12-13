//! A worker generation cutover can resume a session on the Machine's
//! retained declaration after the Controller has re-pinned it as dormant.
use super::*;

pub(super) fn candidate(
    shared: &Shared,
    meta: &crate::model::SessionMeta,
    worker: &WorkerSnapshot,
    launch: &StartSession,
) -> bool {
    meta.provider == "antigravity"
        && matches_except_release(meta, launch)
        && launch.account_scope.is_none()
        && meta.active_agent_no == launch.agent_no.unwrap_or(1)
        && meta.agent_session_id.is_some()
        && meta.agent_session_id == worker.agent_session_id
        && worker.has_connected_owner()
        && matches!(
            worker.state,
            WorkerState::Running | WorkerState::Busy | WorkerState::Draining
        )
        && meta
            .execution_binding
            .as_ref()
            .is_none_or(|binding| binding.managed().is_none())
        && !shared.hub.has_provider_reload_rollback(&meta.id)
}

/// Run under the registered account's snapshot lock. Never infer
/// compatibility from a matching account UUID or version string alone.
pub(super) fn reconcile(
    shared: &Shared,
    meta: &crate::model::SessionMeta,
    worker: &WorkerSnapshot,
    launch: &StartSession,
    profile: Option<&crate::provider_account::NativeProfileReceipt>,
) -> Result<()> {
    let catalog = shared
        .adoption_catalog
        .get()
        .context("missing Provider catalog")?;
    let package = |version: &str, digest: &str| {
        catalog
            .package(&meta.provider, version, digest)
            .context("missing retained Provider release")
    };
    let declared = package(&meta.provider_version, &meta.provider_generation_digest)?;
    let running = package(&launch.provider_version, &launch.provider_generation_digest)?;
    anyhow::ensure!(
        crate::provider_account::native_release_compatible(&declared.manifest, &running.manifest)
            && declared.manifest.runtime.behavior == running.manifest.runtime.behavior
            && launch.provider_behavior.as_ref() == Some(&running.manifest.runtime.behavior),
        "incompatible surviving worker"
    );
    let generation = meta
        .provider_auth_generation
        .context("missing login generation")?;
    let restore = || restore(shared, meta, worker, launch, generation);
    if let Some(profile) = profile {
        let signed_in = package(&profile.provider_version, &profile.generation_digest)?;
        anyhow::ensure!(
            profile.account_id == meta.provider_account_id
                && profile.auth_contract_fingerprint
                    == signed_in.manifest.compatibility.auth_contract_fingerprint
                && crate::provider_account::native_release_compatible(
                    &signed_in.manifest,
                    &running.manifest
                ),
            "incompatible native login"
        );
        restore()
    } else {
        let (vault, _) = portable_vault(shared, meta).context("portable_key_unavailable")?;
        let status = vault
            .status(&meta.provider)
            .context("portable_key_unavailable")?;
        anyhow::ensure!(
            launch.provider_credential_auth_generation.is_none()
                && crate::provider_catalog::account_vault_contract(
                    &running.manifest.authentication
                )
                && crate::provider_account::portable_contract::fingerprint(&running)?
                    == status.auth_contract_fingerprint,
            "incompatible vault contract"
        );
        vault.with_retained_scheduling_generation(
            &meta.provider,
            status.auth_generation,
            generation,
            restore,
        )?
    }
}

fn restore(
    shared: &Shared,
    meta: &crate::model::SessionMeta,
    worker: &WorkerSnapshot,
    launch: &StartSession,
    generation: u64,
) -> Result<()> {
    let _projection =
        snapshot::begin_snapshot_projection(shared, worker).context("stale worker epoch")?;
    anyhow::ensure!(
        !shared.resetting.lock().contains(&meta.id)
            && shared.hub.accepts_runtime_projection(&meta.id),
        "surviving worker is no longer current"
    );
    // A late report cannot displace a live owner already on the declared release.
    let current_owner = shared.workers.lock().get(&meta.id).is_some_and(|existing| {
        existing.has_connected_owner()
            && !matches!(existing.state, WorkerState::Exited | WorkerState::Crashed)
            && existing
                .launch
                .as_ref()
                .is_some_and(|old| matches(meta, old))
    });
    anyhow::ensure!(!current_owner, "declared worker is still connected");
    let carry = crate::core::NamedReleaseCarry {
        session_id: meta.id.clone(),
        auth_generation: generation,
        version: launch.provider_version.clone(),
        digest: launch.provider_generation_digest.clone(),
    };
    shared
        .hub
        .reconcile_provider_release_with_carry(worker, Some((meta, &carry)));
    Ok(())
}
