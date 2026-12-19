//! Journal admission surrounds the synchronous spawn boundary.
use anyhow::{Context as _, Result};
use tokio::process::{Child, Command};

use crate::{
    machine_plugins::MachinePluginStore, provider_account::ProviderAccountId,
    runtime_wire::StartSession,
};

impl super::Broker {
    /// A normal Ensure can encounter a release carry before its predecessor's
    /// lost reaper has recorded exit. Called under the session lifecycle gate
    /// only after the existing binding check refused the declaration. Never
    /// wait for or stop a worker that might still be serving the old release.
    pub(super) async fn reconcile_dormant_account_worker_exit(
        &self,
        key: &crate::provider_account::SessionAgentKey,
        session: &StartSession,
    ) -> Result<bool> {
        anyhow::ensure!(
            *key == session.agent_key(),
            "worker exit agent scope mismatch"
        );
        if session.adopt_only || session.provider_account_id.is_default() {
            return Ok(false);
        }
        let id = &session.session_id;
        {
            // Same lock order as claim_ensure_slot.
            let workers = self.workers.lock();
            if workers.contains_key(id) || self.launching.lock().contains(id) {
                return Ok(false);
            }
        }
        if self.direct_worker_pids.lock().contains_key(id)
            || self.direct_worker_trees.lock().contains(id)
        {
            return Ok(false);
        }
        let store = &self.args.provider_store;
        let Some(previous) = store.account_worker_exit(key)? else {
            return Ok(false);
        };
        if previous.tree_exited || previous.account != session.provider_account_id {
            return Ok(false);
        }
        store.reconcile_account_worker_boot(id)?;
        let receipt = store
            .account_worker_exit(key)?
            .context("worker launch missing")?;
        if receipt.launch != previous.launch || receipt.account != previous.account {
            return Ok(false);
        }
        if receipt.tree_exited {
            return Ok(true);
        }
        if self.args.spawn_mode != super::SpawnMode::SystemdUser {
            return Ok(false);
        }
        if receipt.systemd.is_some() {
            super::systemd_exit::confirm(store, id).await?;
            return Ok(true);
        }
        if receipt.containment.is_some() {
            // A Direct launch is not an unbound, gated systemd launcher.
            return Ok(false);
        }
        let unit = format!("{}.service", super::worker_unit_name(&self.args.socket, id));
        super::systemd_exit::settle_unbound_exited_launcher(store, id, &unit, false).await
    }

    /// Stop scope for a session this Machine holds no declaration for: an
    /// existing fence or launch journal names its account, and a session
    /// that never launched here is fenced now.
    pub(super) async fn absent_account_session_matches(
        &self,
        session: &str,
        account: &ProviderAccountId,
    ) -> bool {
        let store = &self.args.provider_store;
        store
            .account_stop_matches(session, account)
            .unwrap_or(false)
            || store
                .account_worker_exit_current(session)
                .ok()
                .flatten()
                .is_some_and(|receipt| receipt.account == *account)
            || self
                .fence_unlaunched_account_session(session, account)
                .await
    }

    /// A revocation can target a session whose worker never started here
    /// (for example, one that failed before launch). Fence it and record that
    /// absence only when no launch was journaled and nothing runs for it.
    async fn fence_unlaunched_account_session(
        &self,
        session: &str,
        account: &ProviderAccountId,
    ) -> bool {
        if self.launching.lock().contains(session)
            || self.workers.lock().contains_key(session)
            || self.direct_worker_pids.lock().contains_key(session)
        {
            return false;
        }
        if self.args.spawn_mode == super::SpawnMode::SystemdUser {
            let unit = format!(
                "{}.service",
                super::worker_unit_name(&self.args.socket, session)
            );
            match super::systemd_exit::unit_inactive(&unit).await {
                Ok(true) => {}
                Ok(false) => return false,
                Err(error) => {
                    tracing::warn!(session, %error, "unlaunched worker unit state unconfirmed");
                    return false;
                }
            }
        }
        match self
            .args
            .provider_store
            .fence_unlaunched_account_session(session, account)
        {
            Ok(()) => {
                tracing::info!(session, "fenced named session that never launched here");
                true
            }
            Err(error) => {
                tracing::warn!(session, %error, "unlaunched session fence refused");
                false
            }
        }
    }
}

pub(super) fn binding_matches(
    previous: &crate::runtime_wire::StartSession,
    incoming: &crate::runtime_wire::StartSession,
) -> bool {
    previous.provider_account_id == incoming.provider_account_id
        && (incoming.provider_account_id.is_default()
            || (previous.provider == incoming.provider
                && previous.provider_version == incoming.provider_version
                && previous.provider_generation_digest == incoming.provider_generation_digest
                && previous.provider_auth_generation == incoming.provider_auth_generation
                && previous.provider_credential_auth_generation
                    == incoming.provider_credential_auth_generation))
}

pub(super) fn spawn_bound(
    command: &mut Command,
    store: &MachinePluginStore,
    session: &crate::runtime_wire::StartSession,
    containment: Option<&crate::cgroup::ContainmentIdentity>,
    carry: Option<&crate::machine_plugins::VerifiedReleaseCarry>,
    launch_portable: Option<&crate::machine_plugins::PortableReplicaCarryEvidence>,
    launch_native_donor: Option<&crate::machine_plugins::NativeDonorCarryEvidence>,
) -> Result<(Child, Option<uuid::Uuid>)> {
    if session.provider_account_id.is_default() {
        return command
            .spawn()
            .context("spawning account worker")
            .map(|child| (child, None));
    }
    let (child, launch) = store.begin_and_spawn_contained_account_worker(
        session,
        containment,
        carry,
        launch_portable,
        launch_native_donor,
        |launch| {
            command.env(super::systemd_exit::LAUNCH_ENV, launch.to_string());
            command.spawn().context("spawning account worker")
        },
    )?;
    Ok((child, Some(launch)))
}

/// Offload retained-Provider binding verification off the broker's `sessions`
/// and `workers` mutexes so cold verification never delays worker heartbeats.
/// Copies declaration and worker identity under the locks, verifies on Tokio's
/// blocking pool, then revalidates identity under the locks before accepting.
pub(super) async fn account_binding_matches_async(
    broker: &super::Broker,
    session: &StartSession,
    replacing: bool,
) -> Result<bool> {
    for _ in 0..4 {
        let prev_session = broker.sessions.lock().get(&session.session_id).cloned();
        let prev_worker = broker
            .workers
            .lock()
            .get(&session.session_id)
            .map(|worker| {
                (
                    worker.connection_id,
                    worker.epoch.clone(),
                    worker.snapshot.state,
                    worker.snapshot.launch.clone(),
                )
            });

        let store = std::sync::Arc::clone(&broker.args.provider_store);
        let session_owned = session.clone();
        let prev_session_for_check = prev_session.clone();
        let prev_worker_info = prev_worker
            .as_ref()
            .map(|(_, _, state, launch)| (*state, launch.clone()));
        let verified = tokio::task::spawn_blocking(move || -> Result<bool> {
            match store.account_worker_binding_admits(&session_owned, replacing) {
                Ok(true) => {}
                Ok(false) => return Ok(false),
                Err(error)
                    if crate::provider_behavior::is_provider_auth_required_error(
                        &error.to_string(),
                    ) =>
                {
                    return Err(error);
                }
                Err(_) => return Ok(false),
            }
            let carries = |previous: &StartSession| {
                binding_matches(previous, &session_owned)
                    || (!session_owned.provider_account_id.is_default()
                        && store.account_launch_carries(previous, &session_owned))
            };
            let declaration_matches = prev_session_for_check.as_ref().is_none_or(carries);
            let worker_matches = prev_worker_info.as_ref().is_none_or(|(state, launch)| {
                let terminal = matches!(
                    state,
                    crate::runtime_wire::WorkerState::Crashed
                        | crate::runtime_wire::WorkerState::Exited
                );
                launch
                    .as_ref()
                    .map_or(session_owned.provider_account_id.is_default(), |previous| {
                        binding_matches(previous, &session_owned)
                            || ((replacing || terminal) && carries(previous))
                    })
            });
            Ok(declaration_matches && worker_matches)
        })
        .await
        .unwrap_or(Ok(false))?;

        if !verified {
            return Ok(false);
        }
        let session_unchanged =
            broker.sessions.lock().get(&session.session_id) == prev_session.as_ref();
        let worker_unchanged = broker
            .workers
            .lock()
            .get(&session.session_id)
            .map(|worker| {
                (
                    worker.connection_id,
                    &worker.epoch,
                    worker.snapshot.state,
                    &worker.snapshot.launch,
                )
            })
            == prev_worker
                .as_ref()
                .map(|(cid, epoch, state, launch)| (*cid, epoch, *state, launch));
        if session_unchanged && worker_unchanged {
            return Ok(true);
        }
    }
    Ok(false)
}

#[cfg(test)]
pub(super) fn spawn(
    command: &mut Command,
    store: &MachinePluginStore,
    session: &str,
    account: &ProviderAccountId,
) -> Result<(Child, Option<uuid::Uuid>)> {
    let launch = (!account.is_default())
        .then(|| store.begin_account_worker(session, account))
        .transpose()?;
    spawn_reserved(command, store, session, account, launch)
}

#[cfg(test)]
fn spawn_reserved(
    command: &mut Command,
    store: &MachinePluginStore,
    session: &str,
    account: &ProviderAccountId,
    launch: Option<uuid::Uuid>,
) -> Result<(Child, Option<uuid::Uuid>)> {
    if let Some(launch) = launch {
        command.env(super::systemd_exit::LAUNCH_ENV, launch.to_string());
    }
    match command.spawn() {
        Ok(child) => Ok((child, launch)),
        Err(error) => {
            // A synchronous spawn failure did not execute the worker (or
            // systemd-run). Unlike an unsuccessful child exit, it cannot have
            // dispatched a unit or run provider code. Keep unknown state if
            // recording this fact fails; never remove the reservation first.
            if let Some(launch) = launch {
                store
                    .record_account_worker_exit_current(session, account, launch)
                    .with_context(|| {
                        format!("spawn failed ({error}); recording non-start failed")
                    })?;
            }
            Err(error).context("spawning account worker")
        }
    }
}

pub(super) async fn prepare_carry_async(
    store: &std::sync::Arc<MachinePluginStore>,
    session: &StartSession,
    launch_portable: Option<crate::machine_plugins::PortableReplicaCarryEvidence>,
) -> Result<Option<crate::machine_plugins::VerifiedReleaseCarry>> {
    if session.provider_account_id.is_default() {
        return Ok(None);
    }
    let store = std::sync::Arc::clone(store);
    let session_owned = session.clone();
    tokio::task::spawn_blocking(move || {
        store.prepare_contained_account_worker_carry_for_launch(
            &session_owned,
            launch_portable.as_ref(),
        )
    })
    .await
    .context("worker release carry verification task failed")?
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine_protocol::Platform;

    #[test]
    fn named_adoption_cannot_replace_its_authenticated_generation() {
        let original: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
            "session_id":"s", "provider":"claude-code", "provider_account_id":uuid::Uuid::new_v4().to_string(),
            "provider_version":"1", "provider_generation_digest":"digest", "provider_auth_generation":7,
            "cwd":"/fixture", "generation":"worker"
        })).unwrap();
        let mut adoption = original.clone();
        adoption.adopt_only = true;
        assert!(binding_matches(&original, &adoption));
        for field in 0..5 {
            let mut changed = adoption.clone();
            match field {
                0 => changed.provider = "other".into(),
                1 => changed.provider_version = "2".into(),
                2 => changed.provider_generation_digest = "other".into(),
                3 => changed.provider_auth_generation = Some(8),
                _ => changed.provider_auth_generation = None,
            }
            assert!(!binding_matches(&original, &changed));
        }
        let mut legacy = original.clone();
        legacy.provider_account_id = ProviderAccountId::default();
        let mut upgraded = legacy.clone();
        upgraded.provider_auth_generation = Some(8);
        assert!(binding_matches(&legacy, &upgraded));
        assert!(!binding_matches(&original, &legacy));
    }

    #[tokio::test]
    async fn failed_spawn_allows_retry_but_started_child_requires_exit_proof() {
        let temp = tempfile::tempdir().unwrap();
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let mut missing = Command::new(temp.path().join("missing-worker"));
        assert!(spawn(&mut missing, &store, "s", &account).is_err());
        let failed = store.account_worker_exit_current("s").unwrap().unwrap();
        assert!(failed.tree_exited);
        drop(store);
        let store = MachinePluginStore::new(temp.path(), Platform::Linux, "x86_64".into()).unwrap();
        let (mut child, launch) = spawn(&mut Command::new("true"), &store, "s", &account).unwrap();
        assert!(child.wait().await.unwrap().success());
        assert_ne!(launch.unwrap(), failed.launch);
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        // Even a successful child exit is not a tree observation.
        assert!(spawn(&mut missing, &store, "s", &account).is_err());
        assert!(
            !store
                .account_worker_exit_current("s")
                .unwrap()
                .unwrap()
                .tree_exited
        );
        assert!(
            store
                .record_account_worker_exit_current("s", &account, failed.launch)
                .is_err()
        );
    }
}
