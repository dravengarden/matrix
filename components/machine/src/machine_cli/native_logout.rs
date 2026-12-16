//! Native command runner and scoped post-logout home cleanup.
use super::*;
use crate::failure_signals::{observe as observe_failure, report as report_failure};
use signal_codes::SignalCode;
use std::process::Stdio;

fn report_record(error: &anyhow::Error, phase: &'static str) {
    report_failure(error, SignalCode::CowboyNativeProfileRecordFailed, phase);
}

/// Historical native command success, never whole-account revocation.
pub(super) struct Outcome {
    pub succeeded: Option<bool>,
}

/// Run the logout and project its outcome for the Controller.
pub(super) async fn observe(
    store: &MachinePluginStore,
    logout: crate::provider_account::NativeLogoutRequest,
) -> Option<crate::provider_account::NativeLogoutObservation> {
    let observation = store.native_observation_guard().await;
    if crate::provider_account::named_only(&logout.provider_id) {
        store
            .reconcile_direct_usage_unit_locked(&logout.account_id, &observation)
            .await
            .inspect_err(|error| report_record(error, "logout_reconcile_usage"))
            .ok()?;
    }
    let outcome = run(
        store,
        &logout.provider_id,
        logout.generation,
        &logout.login_request_id,
        &logout.operation_id,
    )
    .await
    .ok()?;
    let succeeded = outcome.succeeded;
    let persistent_local =
        succeeded == Some(true) && crate::provider_account::named_only(&logout.provider_id);
    Some(crate::provider_account::NativeLogoutObservation {
        process_trees_exited: succeeded.is_some()
            && store
                .native_auth_trees_exited(
                    &logout.provider_id,
                    logout.generation,
                    &logout.login_request_id,
                    &logout.operation_id,
                )
                .inspect_err(|error| report_record(error, "logout_tree_observation"))
                .unwrap_or(false),
        request: logout,
        succeeded,
        profile_cleaned: succeeded == Some(true),
        credential_cleared: persistent_local.then_some(true),
        history_retained: persistent_local.then_some(true),
    })
}

pub(super) async fn run(
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    login: &str,
    operation: &str,
) -> Result<Outcome, String> {
    providers
        .recover_native_auth_processes(provider, generation, login, operation)
        .await
        .inspect_err(|error| report_record(error, "logout_recover"))
        .map_err(|_| "native auth process recovery unconfirmed".to_owned())?;
    let prepared = providers
        .prepare_native_logout(provider, generation, login, operation)
        .inspect_err(|error| report_record(error, "logout_prepare"))
        .map_err(|_| "native logout preparation failed".to_owned())?;
    let crate::machine_plugins::LogoutPreparation::Execute(prepared) = prepared else {
        let crate::machine_plugins::LogoutPreparation::Observed(outcome) = prepared else {
            unreachable!()
        };
        if outcome == Some(true) {
            cleanup(providers, provider, generation, login, operation)?;
        }
        return Ok(Outcome { succeeded: outcome });
    };
    let cowboy_provider_sdk::AuthExecutor::CommandV1 {
        arguments,
        environment,
        ..
    } = prepared.method.executor
    else {
        observe_failure(
            providers.record_native_logout_unstarted(provider, generation, operation),
            SignalCode::CowboyNativeProfileRecordFailed,
            "logout_unstarted",
        );
        return Err("native logout command required".into());
    };
    let (mut command, mut unit_guard) = network_policy::authentication_process_with_network(
        provider,
        &prepared.command,
        &arguments,
        &environment,
        &cowboy_provider_sdk::AuthTerminal::Pipes,
        &prepared.home,
        prepared.network,
    );
    command
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    if unit_guard.bind_cgroup(providers).await.is_err() {
        unit_guard.disarm();
        observe_failure(
            providers.record_native_logout_unstarted(provider, generation, operation),
            SignalCode::CowboyNativeProfileRecordFailed,
            "logout_unstarted",
        );
        return Err("native logout unit cgroup unavailable".to_owned());
    }
    let Ok(containment) = login_process::Containment::prepare(&mut command) else {
        unit_guard.disarm();
        observe_failure(
            providers.record_native_logout_unstarted(provider, generation, operation),
            SignalCode::CowboyNativeProfileRecordFailed,
            "logout_unstarted",
        );
        return Err("native logout containment unavailable".to_owned());
    };
    let child = spawn_admitted_logout(
        providers,
        provider,
        generation,
        operation,
        containment.identity(),
        &mut unit_guard,
        &mut command,
    )?;
    let (_cancel_owner, mut cancel) = tokio::sync::watch::channel(false);
    let (_input_owner, mut input) = tokio::sync::mpsc::channel(1);
    let status = match login_process::run_contained(
        child,
        &mut cancel,
        &mut input,
        tokio::time::Instant::now() + Duration::from_secs(120),
        |_| {},
        containment,
    )
    .await
    {
        Ok(status) => status,
        Err(failure) => {
            let unit_stopped = unit_guard
                .finish(providers, true)
                .await
                .inspect_err(|error| report_record(error, "logout_unit_exit"))
                .is_ok();
            // Preserve confirmed tree + unit exit on timeout/cancel while
            // keeping `succeeded = None` (R3-M2).
            if !matches!(failure, login_process::Failure::Cleanup) && unit_stopped {
                observe_failure(
                    providers
                        .record_native_logout_tree_exited_unknown(provider, generation, operation),
                    SignalCode::CowboyNativeProfileRecordFailed,
                    "logout_tree_exit_unknown",
                );
            }
            return Err("native logout outcome unconfirmed".to_owned());
        }
    };
    unit_guard
        .finish(providers, false)
        .await
        .inspect_err(|error| report_record(error, "logout_unit_exit"))
        .map_err(|_| "native logout unit exit unconfirmed".to_owned())?;
    providers
        .record_native_logout_tree_exit(provider, generation, operation, status.success())
        .inspect_err(|error| report_record(error, "logout_tree_exit"))
        .map_err(|_| "native logout outcome persistence failed".to_owned())?;
    if status.success() {
        cleanup(providers, provider, generation, login, operation)?;
    }
    Ok(Outcome {
        succeeded: Some(status.success()),
    })
}

fn spawn_admitted_logout(
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    operation: &str,
    identity: &crate::cgroup::ContainmentIdentity,
    unit_guard: &mut network_policy::TransientUnitGuard,
    command: &mut tokio::process::Command,
) -> Result<tokio::process::Child, String> {
    let unit = unit_guard
        .unit_binding()
        .map(|(name, path)| (name.to_owned(), path.map(str::to_owned)));
    let mut invoked = false;
    let mut spawn = || {
        invoked = true;
        providers
            .bind_and_spawn_native_logout_process(
                provider,
                generation,
                operation,
                identity,
                unit_guard.unit_binding(),
                || command.spawn(),
            )
            .inspect_err(|error| report_record(error, "logout_bind_spawn"))
    };
    let result = if let Some(lease) = crate::account_admission::current() {
        lease.spawn_bound(
            identity,
            unit.as_ref()
                .map(|(unit, path)| (unit.as_str(), path.as_deref())),
            None,
            spawn,
        )
    } else {
        spawn()
    };
    match result {
        Ok(child) => Ok(child),
        Err(_) => {
            unit_guard.disarm();
            if !invoked {
                observe_failure(
                    providers.record_native_logout_unstarted(provider, generation, operation),
                    SignalCode::CowboyNativeProfileRecordFailed,
                    "logout_unstarted",
                );
            }
            Err("native logout spawn unconfirmed".into())
        }
    }
}

fn cleanup(
    providers: &MachinePluginStore,
    provider: &str,
    generation: u64,
    login: &str,
    operation: &str,
) -> Result<(), String> {
    providers
        .cleanup_logged_out_native_profile(provider, generation, login, operation)
        .inspect_err(|error| report_record(error, "logout_cleanup"))
        .map_err(|_| "native profile cleanup unconfirmed".to_owned())
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    mod signal_evidence;
    use super::*;

    #[tokio::test]
    async fn account_admission_native_logout_refused_before_bind_settles_journal() {
        use crate::machine_protocol::account_admission::HolderKind;
        let temp = tempfile::tempdir().unwrap();
        let root = MachinePluginStore::new_for_account_fence_test(temp.path());
        let account = uuid::Uuid::new_v4().to_string().try_into().unwrap();
        let store = root.for_account(&account).unwrap();
        let path = store.seed_unstarted_native_auth_for_test(true);
        store
            .admissions
            .mark_serialized_for_test("claude-code", &account);
        let lease = store
            .admissions
            .reserve(
                "claude-code",
                &account,
                HolderKind::Logout,
                "logout-1",
                None,
            )
            .unwrap()
            .unwrap();
        let holder = store
            .admissions
            .query("claude-code", &account)
            .unwrap()
            .unwrap();
        let ticket = store.admissions.begin_stop(&holder).unwrap();
        let (mut command, mut unit) = network_policy::authentication_process_with_network(
            "claude-code",
            Path::new("false"),
            &[],
            &BTreeMap::new(),
            &cowboy_provider_sdk::AuthTerminal::Pipes,
            temp.path(),
            Some(cowboy_provider_sdk::RuntimeNetworkPolicy::Ipv4OnlyV1),
        );
        assert!(unit.unit_binding().is_some());
        let identity = crate::cgroup::ContainmentIdentity {
            owner: crate::cgroup::ProcessOwner::current().unwrap(),
            directory: PathBuf::from("/sys/fs/cgroup")
                .join(format!("agent-contained-{}", uuid::Uuid::new_v4())),
            device: 1,
            inode: 1,
            root_inode: Some(1),
        };
        let result = crate::account_admission::scope(Some(lease), async {
            spawn_admitted_logout(
                &store,
                "claude-code",
                1,
                "logout-1",
                &identity,
                &mut unit,
                &mut command,
            )
        })
        .await;
        assert!(result.is_err());
        assert!(unit.unit_binding().is_none());
        let profile: serde_json::Value =
            serde_json::from_slice(&std::fs::read(path).unwrap()).unwrap();
        assert_eq!(profile["logout"]["process_tree_exited"], true);
        assert!(profile["logout"]["succeeded"].is_null());
        assert!(profile["logout"]["process"]["containment"].is_null());
        ticket.finish(&store).await.unwrap();
    }
}
