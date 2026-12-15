use super::*;
use crate::provider_account::{AccountFenceAction, AccountFenceRequest, AccountRemoveRequest};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::os::unix::process::ExitStatusExt;
use std::process::{ExitStatus, Output};

fn package(source: &str) -> ProviderPackage {
    let source: cowboy_provider_sdk::StandardProviderSource = serde_json::from_str(source).unwrap();
    cowboy_provider_sdk::build_package(source.compile().unwrap()).unwrap()
}

fn ok_output(stdout: &str) -> Output {
    Output {
        status: ExitStatus::from_raw(0),
        stdout: stdout.as_bytes().to_vec(),
        stderr: Vec::new(),
    }
}

fn err_output(stderr: &str) -> Output {
    Output {
        status: ExitStatus::from_raw(1 << 8),
        stdout: Vec::new(),
        stderr: stderr.as_bytes().to_vec(),
    }
}

fn absent_unit(unit: &str) -> Output {
    ok_output(&format!(
        "Id={unit}\nLoadState=not-found\nActiveState=inactive\nSubState=dead\nJob=\nControlGroup=\nInvocationID=\nTasksCurrent=[not set]\nSliceOf=\n"
    ))
}

fn clean_store(root: &Path) -> (MachinePluginStore, PathBuf, PathBuf, PathBuf) {
    let legacy_root = root.join("legacy-sandbox");
    let passwd = root.join("passwd");
    let cgroup_root = root.join("cgroup");
    fs::create_dir_all(&cgroup_root).unwrap();
    fs::write(cgroup_root.join("cgroup.controllers"), "cpu memory pids\n").unwrap();
    fs::write(
        &passwd,
        "root:x:0:0:root:/root:/bin/sh\nubuntu:x:1000:1000::/home/ubuntu:/bin/sh\n",
    )
    .unwrap();
    let store = MachinePluginStore::new(root, Platform::Linux, "x86_64".into())
        .unwrap()
        .with_legacy_sandbox_env(LegacySandboxEnv {
            root: legacy_root.clone(),
            passwd: passwd.clone(),
            systemctl: Some(std::sync::Arc::new(|args| {
                if args.contains(&"show") {
                    let unit = args.last().copied().unwrap_or("");
                    if unit == systemd::DIRECT_USER_UNIT_SLICE {
                        Ok(ok_output(&format!(
                            "Id={unit}\nLoadState=loaded\nControlGroup=/user.slice/user-1000.slice/user@1000.service/app.slice\n"
                        )))
                    } else {
                        Ok(absent_unit(unit))
                    }
                } else {
                    Ok(ok_output(""))
                }
            })),
            cgroup_root: Some(cgroup_root.clone()),
        });
    store.set_service_id("svc-test".into());
    (store, legacy_root, passwd, cgroup_root)
}

#[test]
fn retired_account_sandbox_packages_report_unavailable() {
    let mut antigravity = package(include_str!(
        "../../../../plugins/antigravity/provider.json"
    ));
    assert!(!sandboxed(&antigravity));
    assert!(MachinePluginStore::account_sandbox_unavailable(&antigravity).is_none());
    antigravity.manifest.runtime.isolation =
        Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1);
    assert!(sandboxed(&antigravity));
    let detail = MachinePluginStore::account_sandbox_unavailable(&antigravity).unwrap();
    assert!(detail.contains("retired account_sandbox_v1"), "{detail}");
}

#[test]
fn direct_account_fences_order_revisions_and_separate_unordered_ops() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let scoped = store.for_account(&account).unwrap();
    scoped.ensure_account_not_fenced("antigravity").unwrap();

    let req = |op: &str, action: AccountFenceAction, rev: Option<u64>| AccountFenceRequest {
        operation_id: op.into(),
        provider_id: "antigravity".into(),
        account_id: account.clone(),
        action,
        revision: rev,
    };

    // Ordered stop at revision 5.
    let stop = store
        .account_sandbox_fence(&req("op-stop-5", AccountFenceAction::Stop, Some(5)))
        .unwrap();
    assert!(stop.fenced);
    assert!(scoped.ensure_account_not_fenced("antigravity").is_err());

    // Exact replay succeeds and keeps sync durable.
    let replay = store
        .account_sandbox_fence(&req("op-stop-5", AccountFenceAction::Stop, Some(5)))
        .unwrap();
    assert_eq!(replay.fence_epoch, stop.fence_epoch);
    assert!(replay.fenced);

    // Stale admit revision is rejected.
    let stale = store
        .account_sandbox_fence(&req("op-admit-4", AccountFenceAction::Admit, Some(4)))
        .unwrap_err()
        .to_string();
    assert!(stale.contains("conflict"), "{stale}");

    // Unrevisioned admit cannot clear a revisioned stop (H8).
    let unrev_admit = store
        .account_sandbox_fence(&req("op-unrev-admit", AccountFenceAction::Admit, None))
        .unwrap_err()
        .to_string();
    assert!(unrev_admit.contains("conflict"), "{unrev_admit}");
    assert!(scoped.ensure_account_not_fenced("antigravity").is_err());

    // Unrevisioned stop tightens without consuming revision 6 (H8).
    let unrev_stop = store
        .account_sandbox_fence(&req("op-unrev-stop", AccountFenceAction::Stop, None))
        .unwrap();
    assert!(unrev_stop.fenced);

    // Legitimate Controller admit at revision 6 succeeds (not poisoned by unrev stop).
    let admit6 = store
        .account_sandbox_fence(&req("op-admit-6", AccountFenceAction::Admit, Some(6)))
        .unwrap();
    assert!(!admit6.fenced);
    scoped.ensure_account_not_fenced("antigravity").unwrap();

    // Unrevisioned stop after ordered admit tightens again; replaying admit 6 must NOT clear it.
    let tightened = store
        .account_sandbox_fence(&req("op-unrev-stop-2", AccountFenceAction::Stop, None))
        .unwrap();
    assert!(tightened.fenced);
    assert!(scoped.ensure_account_not_fenced("antigravity").is_err());
    assert!(
        store
            .account_sandbox_fence(&req("op-admit-6", AccountFenceAction::Admit, Some(6)))
            .is_err()
    );
    // Ordered admit at revision 7 clears it.
    let admit7 = store
        .account_sandbox_fence(&req("op-admit-7", AccountFenceAction::Admit, Some(7)))
        .unwrap();
    assert!(!admit7.fenced);
    scoped.ensure_account_not_fenced("antigravity").unwrap();

    // Only named-only Providers use account fences.
    let mut codex = req("op-codex", AccountFenceAction::Stop, Some(1));
    codex.provider_id = "codex".into();
    assert!(store.account_sandbox_fence(&codex).is_err());
}

#[test]
fn fencing_before_first_login_keeps_native_tree_clean_for_maintenance() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-prefence".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(1),
        })
        .unwrap();
    // M16: control file lives outside `accounts/<id>/providers/<p>/native`.
    let native_dir = store
        .auth_base
        .join("accounts")
        .join(account.as_str())
        .join("providers/antigravity/native");
    assert!(!native_dir.exists());
    assert!(
        store
            .account_control_path(&account, "antigravity")
            .is_file()
    );
    assert!(
        store
            .retained_native_generations("antigravity")
            .unwrap()
            .is_empty()
    );
    native_profile::ensure_revoked(&native_dir, account.as_str(), "antigravity").unwrap();
}

#[test]
fn missing_control_honors_legacy_disposition_and_fails_closed_when_unreadable() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let legacy_acct = legacy_root.join("accounts").join(&key);
    fs::create_dir_all(&legacy_acct).unwrap();
    let meta = legacy_acct.join("meta.json");
    fs::write(
        &meta,
        serde_json::json!({
            "schema": 1,
            "fence_epoch": 3,
            "fenced": 3,
            "disposition": {
                "revision": 5,
                "operation_id": "legacy-stop-5",
                "action": "stop"
            }
        })
        .to_string(),
    )
    .unwrap();

    // M9: Legacy stop blocks direct launches and rejects stale Admit rev 4.
    let scoped = store.for_account(&account).unwrap();
    assert!(scoped.ensure_account_not_fenced("antigravity").is_err());
    let stale = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "admit-4".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(4),
        })
        .unwrap_err()
        .to_string();
    assert!(stale.contains("conflict"), "{stale}");

    // Unreadable legacy meta.json fails closed for launches and Admit (skip if running as root).
    if rustix::process::geteuid().as_raw() != 0 {
        fs::set_permissions(&meta, fs::Permissions::from_mode(0o000)).unwrap();
        assert!(scoped.ensure_account_not_fenced("antigravity").is_err());
        assert!(
            store
                .account_sandbox_fence(&AccountFenceRequest {
                    operation_id: "admit-6".into(),
                    provider_id: "antigravity".into(),
                    account_id: account.clone(),
                    action: AccountFenceAction::Admit,
                    revision: Some(6),
                })
                .is_err()
        );
        // Stop still tightens monotonically onto direct state.
        let stop = store
            .account_sandbox_fence(&AccountFenceRequest {
                operation_id: "stop-7".into(),
                provider_id: "antigravity".into(),
                account_id: account.clone(),
                action: AccountFenceAction::Stop,
                revision: Some(7),
            })
            .unwrap();
        assert!(stop.fenced);
        fs::set_permissions(&meta, fs::Permissions::from_mode(0o600)).unwrap();
    }
}

#[test]
fn removal_enforces_fence_quiescence_tombstone_replay_and_legacy_absence() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, passwd, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let scoped = store.for_account(&account).unwrap();
    let home = scoped.native_profile_root("antigravity").join("home");
    fs::create_dir_all(home.join(".gemini")).unwrap();
    fs::write(home.join(".gemini/token"), b"secret").unwrap();

    let request = AccountRemoveRequest {
        operation_id: "op-remove-1".into(),
        provider_id: "antigravity".into(),
        account_id: account.clone(),
    };

    // H5: Unfenced removal is refused.
    assert!(store.account_sandbox_remove(&request).is_err());
    assert!(home.exists());

    // Fence account at revision 5.
    store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-stop-5".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(5),
        })
        .unwrap();

    // H5: Unconfirmed worker exit blocks removal.
    let launch = store.begin_account_worker("sess-live", &account).unwrap();
    assert!(store.account_sandbox_remove(&request).is_err());
    assert!(home.exists());
    store
        .record_account_worker_exit_current("sess-live", &account, launch)
        .unwrap();

    // H7: Residual legacy account dir & system user prevent confirming both flags.
    let legacy_acct = legacy_root.join("accounts").join(&key);
    fs::create_dir_all(&legacy_acct).unwrap();
    fs::write(legacy_acct.join("home.img"), b"rollback-img").unwrap();
    let pw = fs::read_to_string(&passwd).unwrap();
    let pw = format!("{pw}cga-{key}:x:999:999::/nonexistent:/sbin/nologin\n");
    fs::write(&passwd, &pw).unwrap();

    let partial = store.account_sandbox_remove(&request).unwrap();
    assert!(!partial.home_removed);
    assert!(!partial.user_removed);
    // Direct home was deleted, tombstone persists.
    assert!(!home.exists());

    // Different operation_id conflicts with in-progress removal.
    let conflict_req = AccountRemoveRequest {
        operation_id: "op-remove-other".into(),
        ..request.clone()
    };
    assert!(store.account_sandbox_remove(&conflict_req).is_err());

    // Clean legacy image & user, then retry exact operation_id -> confirmed!
    fs::remove_dir_all(&legacy_acct).unwrap();
    fs::write(&passwd, "root:x:0:0:root:/root:/bin/sh\n").unwrap();
    let done = store.account_sandbox_remove(&request).unwrap();
    assert!(done.home_removed && done.user_removed);

    // H5: Delayed Admit (even at higher revision or unrevisioned) is refused!
    assert!(
        store
            .account_sandbox_fence(&AccountFenceRequest {
                operation_id: "op-admit-6".into(),
                provider_id: "antigravity".into(),
                account_id: account.clone(),
                action: AccountFenceAction::Admit,
                revision: Some(6),
            })
            .is_err()
    );

    // H5: Replaying completed Remove returns recorded observation WITHOUT deleting recreated home!
    fs::create_dir_all(&home).unwrap();
    fs::write(home.join("fresh"), b"recreated").unwrap();
    let replayed = store.account_sandbox_remove(&request).unwrap();
    assert!(replayed.home_removed && replayed.user_removed);
    assert!(home.join("fresh").exists());

    // Non-named-only Provider is refused.
    let mut codex = request;
    codex.provider_id = "codex".into();
    assert!(store.account_sandbox_remove(&codex).is_err());
}

#[test]
fn removal_refuses_symlinked_provider_or_native_directories() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let victim: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let attacker: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();

    let victim_home = store
        .for_account(&victim)
        .unwrap()
        .native_profile_root("antigravity")
        .join("home");
    fs::create_dir_all(&victim_home).unwrap();
    fs::write(victim_home.join("secret"), b"victim").unwrap();

    let attacker_providers = store
        .auth_base
        .join("accounts")
        .join(attacker.as_str())
        .join("providers");
    fs::create_dir_all(&attacker_providers).unwrap();
    symlink(
        store
            .auth_base
            .join("accounts")
            .join(victim.as_str())
            .join("providers/antigravity"),
        attacker_providers.join("antigravity"),
    )
    .unwrap();

    store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "stop-attacker".into(),
            provider_id: "antigravity".into(),
            account_id: attacker.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(1),
        })
        .unwrap();
    assert!(
        store
            .account_sandbox_remove(&AccountRemoveRequest {
                operation_id: "rm-attacker".into(),
                provider_id: "antigravity".into(),
                account_id: attacker,
            })
            .is_err()
    );
    assert!(victim_home.join("secret").exists());
}

#[test]
#[allow(clippy::too_many_lines)]
fn legacy_unit_checks_fail_closed_and_verify_jobs_cgroup_and_account_scope() {
    let root = tempfile::tempdir().unwrap();
    let (base_store, legacy_root, passwd, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = base_store.legacy_account_key(&account).unwrap();
    let unit = format!("cga-{key}-runtime-1.service");

    let with_hook = |hook: SystemctlHook| {
        base_store.with_legacy_sandbox_env(LegacySandboxEnv {
            root: legacy_root.clone(),
            passwd: passwd.clone(),
            systemctl: Some(hook),
            cgroup_root: Some(cgroup_root.clone()),
        })
    };

    // 1. Failed systemctl exits fail closed.
    let failing = with_hook(std::sync::Arc::new(|_| Ok(err_output("dbus error"))));
    assert!(failing.confirm_account_unit_gone(&unit).is_err());
    assert!(failing.confirm_account_cga_units_gone(&account).is_err());

    // 2. Queued job on inactive/failed unit fails closed.
    let queued = with_hook(std::sync::Arc::new({
        let u = unit.clone();
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            if args.first() == Some(&"show") && target == u {
                Ok(ok_output(&format!(
                    "Id={u}\nLoadState=loaded\nActiveState=failed\nJob=42 start\nControlGroup=\n"
                )))
            } else if args.first() == Some(&"show") {
                Ok(absent_unit(target))
            } else {
                Ok(ok_output(""))
            }
        }
    }));
    assert!(queued.confirm_account_unit_gone(&unit).is_err());

    // 3. Failed unit with populated cgroup fails closed.
    let cg_rel = format!("/system.slice/{unit}");
    let cg_dir = cgroup_root.join(cg_rel.trim_start_matches('/'));
    fs::create_dir_all(&cg_dir).unwrap();
    fs::write(cg_dir.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(cg_dir.join("cgroup.procs"), "12345\n").unwrap();
    let populated = with_hook(std::sync::Arc::new({
        let u = unit.clone();
        let cg = cg_rel.clone();
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            if args.first() == Some(&"show") && target == u {
                Ok(ok_output(&format!(
                    "Id={u}\nLoadState=loaded\nActiveState=failed\nJob=\nControlGroup={cg}\n"
                )))
            } else if args.first() == Some(&"show") {
                Ok(absent_unit(target))
            } else {
                Ok(ok_output(""))
            }
        }
    }));
    assert!(populated.confirm_account_unit_gone(&unit).is_err());

    // Once cgroup is empty, confirm succeeds.
    fs::write(cg_dir.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(cg_dir.join("cgroup.procs"), "").unwrap();
    populated.confirm_account_unit_gone(&unit).unwrap();

    // 4. Queued list-jobs entry fails closed even when list-units is empty.
    let pending_job = with_hook(std::sync::Arc::new({
        let u = unit.clone();
        let pattern = format!("cga-{key}-*");
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            if args.first() == Some(&"list-jobs") && target == pattern {
                Ok(ok_output(&format!("99 {u} start waiting\n")))
            } else if args.first() == Some(&"show") {
                Ok(absent_unit(target))
            } else {
                Ok(ok_output(""))
            }
        }
    }));
    let err = pending_job
        .confirm_account_cga_units_gone(&account)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains("legacy account sandbox jobs remain queued"),
        "{err}"
    );

    // 5. Account-scoped query passes `cga-<key>-*`, `cowboy-accounts-<key>.slice`,
    //    or the legacy daemon fence units `cowboy-account-sandbox.{socket,service}`.
    let scoped_check = with_hook(std::sync::Arc::new({
        let expected_pattern = format!("cga-{key}-*");
        let expected_slice = format!("cowboy-accounts-{key}.slice");
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            assert!(
                target == expected_pattern
                    || target == expected_slice
                    || target == "cowboy-account-sandbox.socket"
                    || target == "cowboy-account-sandbox.service",
                "unexpected unscoped systemctl args: {args:?}"
            );
            if args.contains(&"show") {
                Ok(absent_unit(target))
            } else {
                Ok(ok_output(""))
            }
        }
    }));
    scoped_check
        .confirm_account_cga_units_gone(&account)
        .unwrap();

    // 5b. Daemon restarting (`InvocationID` changing across double list-units) fails closed.
    let daemon_restarted = with_hook(std::sync::Arc::new({
        let seen = std::sync::atomic::AtomicUsize::new(0);
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            if args.contains(&"show") {
                let inv = if target == "cowboy-account-sandbox.service" {
                    let n = seen.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
                    format!("inv-{n}")
                } else {
                    String::new()
                };
                Ok(ok_output(&format!(
                    "Id={target}\nLoadState=loaded\nActiveState=inactive\nSubState=dead\nJob=\nControlGroup=\nInvocationID={inv}\nTasksCurrent=[not set]\nSliceOf=\n"
                )))
            } else {
                Ok(ok_output(""))
            }
        }
    }));
    let err = daemon_restarted
        .confirm_account_cga_units_gone(&account)
        .unwrap_err()
        .to_string();
    assert!(err.contains("daemon changed invocation"), "{err}");

    // 6. Missing retained package for a named_only session still enforces legacy unit check!
    let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-missing-pkg",
        "provider": "antigravity",
        "provider_account_id": account.as_str(),
        "provider_version": "0.2.43",
        "provider_generation_digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "provider_auth_generation": 1,
        "cwd": "/tmp",
        "generation": "gen-1"
    }))
    .unwrap();
    failing.begin_bound_account_worker(&launch).unwrap();
    assert!(
        failing
            .confirm_session_account_units_gone(&crate::provider_account::SessionAgentKey::new(
                "sess-missing-pkg",
                1
            ))
            .is_err()
    );
    scoped_check
        .confirm_session_account_units_gone(&crate::provider_account::SessionAgentKey::new(
            "sess-missing-pkg",
            1,
        ))
        .unwrap();
}

#[tokio::test]
#[allow(clippy::too_many_lines)]
async fn cached_retired_account_sandbox_package_is_refused_before_staging_and_reactivation() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());

    let mut retired_manifest = package(include_str!(
        "../../../../plugins/antigravity/provider.json"
    ))
    .manifest;
    retired_manifest.version = "0.2.43".into();
    retired_manifest.runtime.isolation =
        Some(cowboy_provider_sdk::RuntimeIsolationPolicy::AccountSandboxV1);
    let retired = cowboy_provider_sdk::build_package(retired_manifest).unwrap();
    let mut plugin_manifest: cowboy_plugin_sdk::PluginManifest =
        serde_json::from_str(include_str!("../../../../plugins/antigravity/plugin.json")).unwrap();
    plugin_manifest.version = retired.manifest.version.clone();
    let component_release = plugin_manifest.component_release.clone();
    let plugin_pkg = cowboy_plugin_sdk::PluginPackage::new(
        plugin_manifest,
        component_release.clone(),
        PluginPayload::AgentProvider(Box::new(retired.clone())),
    )
    .unwrap();
    let pkg_bytes = plugin_pkg.canonical_bytes().unwrap();
    let publisher_dir = tempfile::tempdir().unwrap();
    let publisher =
        crate::machine_auth::MachineIdentity::load_or_create(publisher_dir.path()).unwrap();
    let mut release = cowboy_plugin_sdk::PluginRelease {
        release_schema: plugin_pkg.minimum_release_schema(),
        plugin_id: retired.manifest.id.clone(),
        plugin_version: retired.manifest.version.clone(),
        plugin_kind: cowboy_plugin_sdk::PluginKind::AgentProvider,
        package_digest: cowboy_plugin_sdk::PluginPackage::artifact_digest(&pkg_bytes),
        artifact_digest: String::new(),
        artifact_url: "https://example.invalid/antigravity.cowboy-plugin".into(),
        publisher: retired.manifest.publisher.clone(),
        contract_fingerprint: plugin_pkg.contract_fingerprint.clone(),
        component_release,
        host_bundle_digest: None,
        signature: String::new(),
        supported_platforms: retired
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|p| cowboy_provider_sdk::PlatformTarget {
                os: p.os.clone(),
                architecture: p.architecture.clone(),
            })
            .collect(),
        runtime_artifacts: retired
            .manifest
            .runtime
            .platforms
            .iter()
            .map(|p| PluginRuntimeArtifacts {
                os: p.os.clone(),
                architecture: p.architecture.clone(),
                components: p
                    .private_components
                    .iter()
                    .map(|c| cowboy_plugin_sdk::ReleasedPluginComponent {
                        kind: match c.kind {
                            cowboy_provider_sdk::PrivateComponentKind::ProviderCli => {
                                PluginComponentKind::AgentCli
                            }
                            cowboy_provider_sdk::PrivateComponentKind::ProviderAdapter => {
                                PluginComponentKind::AgentAdapter
                            }
                            cowboy_provider_sdk::PrivateComponentKind::ProviderGateway => {
                                PluginComponentKind::AgentGateway
                            }
                            cowboy_provider_sdk::PrivateComponentKind::AcpRuntime => {
                                PluginComponentKind::AcpRuntime
                            }
                        },
                        slot: c.slot.clone(),
                        dependency: c.dependency.clone(),
                        version: retired
                            .manifest
                            .runtime
                            .dependencies
                            .iter()
                            .find(|d| d.id == c.dependency)
                            .map_or_else(|| "1.0.0".into(), |d| d.version.clone()),
                        command: c.command.clone(),
                        artifact_url: format!("https://example.invalid/{}", c.command),
                        artifact_digest: format!(
                            "sha256:{:x}",
                            Sha256::digest(b"#!/bin/sh\nexit 0\n")
                        ),
                        artifact_format: PluginArtifactFormat::Raw,
                        entrypoint: None,
                        probe: cowboy_plugin_sdk::PluginArtifactProbe {
                            args: vec!["--version".to_owned()],
                            timeout_ms: 1_000,
                        },
                    })
                    .collect(),
            })
            .collect(),
    };
    release.artifact_digest = release.computed_artifact_digest().unwrap();
    release.signature = publisher
        .sign_namespaced(PLUGIN_RELEASE_SIGNATURE_NAMESPACE, &release.proof())
        .unwrap();

    // Seed an already-cached retired generation on disk (simulating a pre-retirement install).
    let gen_name = release
        .artifact_digest
        .trim_start_matches("sha256:")
        .to_owned();
    let content = store
        .plugin_root("antigravity")
        .join("generations")
        .join(&gen_name)
        .join("content");
    let runtime_dir = content.join("runtime");
    fs::create_dir_all(&runtime_dir).unwrap();
    let stub_bytes = b"#!/bin/sh\nexit 0\n";
    let stub_digest = format!("sha256:{:x}", Sha256::digest(stub_bytes));
    let platform = matching_payload(&retired, &store.platform, &store.architecture).unwrap();
    let mut commands = serde_json::Map::new();
    for comp in &platform.private_components {
        let rel_bin = format!("runtime/{}-{}/bin", comp.kind.as_str(), comp.slot);
        let bin = content.join(&rel_bin);
        if let Some(parent) = bin.parent() {
            fs::create_dir_all(parent).unwrap();
        }
        fs::write(&bin, stub_bytes).unwrap();
        fs::set_permissions(&bin, fs::Permissions::from_mode(0o700)).unwrap();
        commands.insert(
            comp.command.clone(),
            serde_json::json!({
                "executable": rel_bin,
                "artifact": rel_bin,
                "artifact_digest": stub_digest,
            }),
        );
    }
    fs::write(
        runtime_dir.join("metadata.json"),
        serde_json::to_vec(&serde_json::json!({
            "schema_version": 2,
            "commands": commands,
        }))
        .unwrap(),
    )
    .unwrap();
    fs::write(
        content.join("package.cowboy-provider"),
        retired.canonical_bytes().unwrap(),
    )
    .unwrap();
    fs::write(content.join("package.cowboy-plugin"), &pkg_bytes).unwrap();
    fs::write(
        content.join("plugin-release.json"),
        serde_json::to_vec(&release).unwrap(),
    )
    .unwrap();
    fs::write(
        content.join("publisher.pub"),
        publisher.public_key().as_bytes(),
    )
    .unwrap();

    // M15 (reactivate): Refuses reactivating cached retired generation.
    let err = store
        .reactivate("antigravity", &release.artifact_digest)
        .await
        .unwrap_err()
        .to_string();
    assert!(err.contains("retired account_sandbox_v1"), "{err}");

    // M15 (install): Refuses installing/reusing cached retired package BEFORE staging or activation.
    let desired = DesiredPlugin {
        release,
        package_base64: base64::engine::general_purpose::STANDARD.encode(&pkg_bytes),
        publisher_public_key: publisher.public_key().to_owned(),
        host_bundle_base64: None,
    };
    let err = store.install(&desired).await.unwrap_err().to_string();
    assert!(err.contains("retired account_sandbox_v1"), "{err}");
    assert!(!store.plugin_root("antigravity").join("active").exists());
}

#[test]
fn unreadable_legacy_meta_blocks_admit_after_stop_until_resolved() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let legacy_account_dir = legacy_root.join("accounts").join(&key);
    fs::create_dir_all(&legacy_account_dir).unwrap();
    let legacy_meta = legacy_account_dir.join("meta.json");
    fs::write(
        &legacy_meta,
        serde_json::json!({
            "fenced": 1_700_000_000_000_u64,
            "fence_epoch": 3,
            "disposition": { "revision": 10, "operation_id": "op-stop-10", "action": "stop" }
        })
        .to_string(),
    )
    .unwrap();
    // Simulate root-owned 0600 meta.json unreadable by unprivileged cowboy-machine.
    fs::set_permissions(&legacy_meta, fs::Permissions::from_mode(0o000)).unwrap();

    // R2-H4: Local Stop rev 8 still succeeds (fail-safe) AND records
    // `legacy_disposition_unresolved: true` so delayed Admit rev 9 is blocked!
    let stop8 = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-stop-8".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(8),
        })
        .unwrap();
    assert!(stop8.fenced);
    let err = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-admit-9".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(9),
        })
        .unwrap_err()
        .to_string();
    assert!(err.contains("legacy"), "{err}");
    // R3-H6: Disappearing legacy metadata must NOT clear `legacy_disposition_unresolved`!
    let backup = legacy_account_dir.join("meta.json.bak");
    fs::rename(&legacy_meta, &backup).unwrap();
    let missing_err = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-admit-9".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(9),
        })
        .unwrap_err()
        .to_string();
    assert!(missing_err.contains("unresolved"), "{missing_err}");
    fs::rename(&backup, &legacy_meta).unwrap();
    // Restore readability: reconciliation merges legacy rev 10 so Admit rev 9 still conflicts!
    fs::set_permissions(&legacy_meta, fs::Permissions::from_mode(0o600)).unwrap();
    let conflict = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-admit-9".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(9),
        })
        .unwrap_err()
        .to_string();
    assert!(conflict.contains("superseded by 10"), "{conflict}");
    // Newer Admit rev 11 succeeds once legacy metadata is resolved.
    let admit11 = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-admit-11".into(),
            provider_id: "antigravity".into(),
            account_id: account,
            action: AccountFenceAction::Admit,
            revision: Some(11),
        })
        .unwrap();
    assert!(!admit11.fenced);
}

#[test]
fn removal_fences_unblocked_cleans_backups_protects_partial_retry_and_replays_offline() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, passwd, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();

    // Seed persistent home + migration backup + staging dir + generations/.
    let native = store
        .auth_base
        .join("accounts")
        .join(account.as_str())
        .join("providers/antigravity/native");
    fs::create_dir_all(native.join("home")).unwrap();
    fs::write(native.join("home/token.json"), b"secret").unwrap();
    fs::create_dir_all(native.join("home.pre-migration.20261128")).unwrap();
    fs::write(native.join("home.pre-migration.20261128/old"), b"backup").unwrap();
    fs::create_dir_all(native.join(".home.migrating.1234")).unwrap();
    fs::write(native.join(".home.migrating.1234/stage"), b"staging").unwrap();
    fs::create_dir_all(native.join("history")).unwrap();
    fs::write(native.join("history/keep.txt"), b"preserve-me").unwrap();

    // Legacy dir still exists on first removal attempt (partial retry test R2-M3).
    let legacy_dir = legacy_root.join("accounts").join(&key);
    fs::create_dir_all(&legacy_dir).unwrap();

    let req = AccountRemoveRequest {
        operation_id: "op-remove-r2".into(),
        provider_id: "antigravity".into(),
        account_id: account.clone(),
    };
    // R2-H3/R3-H7: Unblocked account fences locally via `fence_for_removal` and
    // persists an operation-scoped removal marker immediately so any delayed Admit
    // is rejected even if teardown fails before deletion.
    store.fence_for_removal(&req).unwrap();
    let admit_err = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-admit-99".into(),
            provider_id: "antigravity".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(99),
        })
        .unwrap_err()
        .to_string();
    assert!(
        admit_err.contains("removed account cannot be readmitted"),
        "{admit_err}"
    );
    let partial = store.account_sandbox_remove(&req).unwrap();
    assert!(!partial.home_removed);
    assert!(partial.user_removed);
    // R2-H7: home + backups + staging all deleted, generations preserved.
    assert!(!native.join("home").exists());
    assert!(!native.join("home.pre-migration.20261128").exists());
    assert!(!native.join(".home.migrating.1234").exists());
    assert!(native.join("history/keep.txt").exists());

    // R2-M3: Recreate a sentinel home before retry; `direct_home_removed == true`
    // ensures retry waiting on legacy cleanup NEVER deletes `native/home` again!
    fs::create_dir_all(native.join("home")).unwrap();
    fs::write(native.join("home/sentinel"), b"keep").unwrap();
    fs::remove_dir_all(&legacy_dir).unwrap();
    let completed = store.account_sandbox_remove(&req).unwrap();
    assert!(completed.home_removed && completed.user_removed);
    assert!(native.join("home/sentinel").exists());

    // R2-M4: Completed removal replays cleanly even when systemctl fails!
    let offline = store.with_legacy_sandbox_env(LegacySandboxEnv {
        root: legacy_root,
        passwd,
        systemctl: Some(std::sync::Arc::new(|_| Ok(err_output("dbus down")))),
        cgroup_root: Some(cgroup_root),
    });
    let replayed = offline
        .replay_completed_account_removal(&req)
        .unwrap()
        .expect("completed tombstone should replay without live probes");
    assert!(replayed.home_removed && replayed.user_removed);
}

#[test]
fn legacy_account_slice_cgroup_and_v2_availability_fail_closed() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, passwd, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();

    // R2-M5/R3-M1: Populated nested cgroup under the real systemd slice hierarchy
    // `cowboy.slice/cowboy-accounts.slice/cowboy-accounts-<key>.slice` fails closed
    // even when `systemctl list-units` and `show` report an empty ControlGroup.
    let nested = cgroup_root
        .join("cowboy.slice")
        .join("cowboy-accounts.slice")
        .join(format!("cowboy-accounts-{key}.slice"))
        .join("orphan.scope");
    fs::create_dir_all(&nested).unwrap();
    fs::write(
        nested.parent().unwrap().join("cgroup.events"),
        "populated 1\n",
    )
    .unwrap();
    fs::write(nested.join("cgroup.events"), "populated 1\n").unwrap();
    assert!(store.confirm_account_cga_units_gone(&account).is_err());

    fs::write(
        nested.parent().unwrap().join("cgroup.events"),
        "populated 0\n",
    )
    .unwrap();
    fs::write(nested.parent().unwrap().join("cgroup.procs"), "").unwrap();
    fs::write(nested.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(nested.join("cgroup.procs"), "").unwrap();
    store.confirm_account_cga_units_gone(&account).unwrap();

    // Missing cgroup.controllers (non-v2 hierarchy) fails closed.
    let no_v2 = root.path().join("cgroup-v1");
    fs::create_dir_all(&no_v2).unwrap();
    let v1_store = store.with_legacy_sandbox_env(LegacySandboxEnv {
        root: legacy_root,
        passwd,
        systemctl: store.legacy_sandbox.systemctl.clone(),
        cgroup_root: Some(no_v2),
    });
    assert!(v1_store.confirm_account_cga_units_gone(&account).is_err());
}

fn active_slice_show(slice: &str) -> String {
    format!(
        "Id={slice}\nLoadState=loaded\nActiveState=active\nSubState=active\nJob=\nControlGroup=/cowboy.slice/cowboy-accounts.slice/{slice}\nTasksCurrent=0\nSliceOf=\n"
    )
}

fn with_slice_probe(
    store: &MachinePluginStore,
    slice: &str,
    show: String,
    override_probe: impl Fn(&[&str]) -> Option<Output> + Send + Sync + 'static,
) -> MachinePluginStore {
    let mut env = (*store.legacy_sandbox).clone();
    let fallback = env.systemctl.take().unwrap();
    let slice = slice.to_owned();
    env.systemctl = Some(std::sync::Arc::new(move |args| {
        if let Some(output) = override_probe(args) {
            return Ok(output);
        }
        if args.first() == Some(&"show") && args.last().copied() == Some(slice.as_str()) {
            return Ok(ok_output(&show));
        }
        fallback(args)
    }));
    store.with_legacy_sandbox_env(env)
}

fn empty_cgroup(dir: &Path) {
    fs::create_dir_all(dir).unwrap();
    fs::write(dir.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(dir.join("cgroup.procs"), "").unwrap();
}

#[test]
fn active_empty_legacy_slice_confirms_account_and_pruned_session() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let slice = format!("cowboy-accounts-{key}.slice");
    empty_cgroup(
        &cgroup_root
            .join("cowboy.slice/cowboy-accounts.slice")
            .join(&slice),
    );

    // The worker's Provider generation no longer exists. Even then, the
    // session can confirm exit from an empty but still active retired slice.
    let launch: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-active-empty-slice",
        "provider": "antigravity",
        "provider_account_id": account.as_str(),
        "provider_version": "0.2.43",
        "provider_generation_digest": "sha256:aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa",
        "provider_auth_generation": 1,
        "cwd": "/tmp",
        "generation": "gen-1"
    }))
    .unwrap();
    store.begin_bound_account_worker(&launch).unwrap();

    for tasks in ["0", "[not set]"] {
        let show =
            active_slice_show(&slice).replace("TasksCurrent=0", &format!("TasksCurrent={tasks}"));
        let active = with_slice_probe(&store, &slice, show, |_| None);
        active.confirm_account_cga_units_gone(&account).unwrap();
        active
            .confirm_session_account_units_gone(&crate::provider_account::SessionAgentKey::new(
                "sess-active-empty-slice",
                1,
            ))
            .unwrap();
    }
}

#[test]
fn legacy_slice_with_unsettled_state_jobs_or_tasks_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let slice = format!("cowboy-accounts-{key}.slice");
    let show = active_slice_show(&slice);
    let reject = |show: String, error: &str| {
        let probe = with_slice_probe(&store, &slice, show, |_| None);
        let err = probe
            .confirm_account_cga_units_gone(&account)
            .unwrap_err()
            .to_string();
        assert!(err.contains(error), "{err}");
    };

    for state in [
        "activating",
        "deactivating",
        "reloading",
        "failed",
        "unknown",
    ] {
        reject(
            show.replace("ActiveState=active", &format!("ActiveState={state}")),
            "unsettled state",
        );
    }
    reject(
        show.replace("LoadState=loaded", "LoadState=not-found"),
        "unsettled state",
    );
    reject(
        show.replace("SubState=active", "SubState=dead"),
        "unsettled state",
    );
    for tasks in ["1", "42", "unknown", ""] {
        reject(
            show.replace("TasksCurrent=0", &format!("TasksCurrent={tasks}")),
            "TasksCurrent",
        );
    }
    reject(show.replace("TasksCurrent=0\n", ""), "missing TasksCurrent");
    reject(show.replace("SliceOf=\n", ""), "missing SliceOf");
    reject(show.replace("Job=\n", "Job=42 stop\n"), "queued job");

    // The independent list-jobs check catches a pending job even though
    // the slice's show result had an empty Job= field.
    let pending = with_slice_probe(&store, &slice, show, {
        let slice = slice.clone();
        move |args| {
            (args.first() == Some(&"list-jobs") && args.last().copied() == Some(slice.as_str()))
                .then(|| ok_output(&format!("99 {slice} stop waiting\n")))
        }
    });
    let err = pending
        .confirm_account_cga_units_gone(&account)
        .unwrap_err()
        .to_string();
    assert!(err.contains("pending systemd jobs"), "{err}");
}

#[test]
fn active_legacy_slice_with_live_cgroup_or_descendant_fails_closed() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let slice = format!("cowboy-accounts-{key}.slice");
    let dir = cgroup_root
        .join("cowboy.slice/cowboy-accounts.slice")
        .join(&slice);
    empty_cgroup(&dir);

    // Do not rely on systemd's reported cgroup path: even a missing
    // ControlGroup must not hide processes in the deterministic hierarchy.
    let show = active_slice_show(&slice).replace(
        &format!("ControlGroup=/cowboy.slice/cowboy-accounts.slice/{slice}"),
        "ControlGroup=",
    );
    let active = with_slice_probe(&store, &slice, show, |_| None);
    for target in [dir.clone(), dir.join("orphan.scope")] {
        empty_cgroup(&target);
        fs::write(target.join("cgroup.procs"), "4242\n").unwrap();
        let err = active
            .confirm_account_cga_units_gone(&account)
            .unwrap_err()
            .to_string();
        assert!(err.contains("live processes"), "{err}");
        fs::write(target.join("cgroup.procs"), "").unwrap();
        fs::write(target.join("cgroup.events"), "populated 1\n").unwrap();
        let err = active
            .confirm_account_cga_units_gone(&account)
            .unwrap_err()
            .to_string();
        assert!(err.contains("still populated"), "{err}");
        fs::write(target.join("cgroup.events"), "populated 0\n").unwrap();
    }
    active.confirm_account_cga_units_gone(&account).unwrap();
}

#[test]
fn active_legacy_slice_requires_all_child_units_inactive() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let key = store.legacy_account_key(&account).unwrap();
    let slice = format!("cowboy-accounts-{key}.slice");
    let unit = format!("cga-{key}-runtime-1.service");
    let active_unit = |unit: &str| {
        ok_output(&format!(
            "Id={unit}\nLoadState=loaded\nActiveState=active\nJob=\nControlGroup=\n"
        ))
    };
    let active = with_slice_probe(&store, &slice, active_slice_show(&slice), {
        let unit = unit.clone();
        let pattern = format!("cga-{key}-*");
        move |args| {
            let target = args.last().copied().unwrap_or_default();
            if args.first() == Some(&"list-units") && target == pattern {
                Some(ok_output(&format!(
                    "{unit} loaded active exited Legacy service\n"
                )))
            } else if args.first() == Some(&"show") && target == unit {
                Some(active_unit(&unit))
            } else {
                None
            }
        }
    });
    let err = active
        .confirm_account_cga_units_gone(&account)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!("unit {unit} is still active")),
        "{err}"
    );

    // An active child without a cga-* name (and without live processes)
    // must also be detected through the slice's own membership property.
    let child = "legacy-leftover.service";
    let show = active_slice_show(&slice).replace("SliceOf=", &format!("SliceOf={child}"));
    let active = with_slice_probe(&store, &slice, show.clone(), move |args| {
        (args.first() == Some(&"show") && args.last().copied() == Some(child))
            .then(|| active_unit(child))
    });
    let err = active
        .confirm_account_cga_units_gone(&account)
        .unwrap_err()
        .to_string();
    assert!(
        err.contains(&format!("unit {child} is still active")),
        "{err}"
    );
    // SliceOf can also contain loaded, inactive child units.
    let inactive = with_slice_probe(&store, &slice, show, move |args| {
        (args.first() == Some(&"show") && args.last().copied() == Some(child)).then(|| {
            ok_output(&format!(
                "Id={child}\nLoadState=loaded\nActiveState=inactive\nJob=\nControlGroup=\n"
            ))
        })
    });
    inactive.confirm_account_cga_units_gone(&account).unwrap();
}

#[tokio::test]
async fn durable_direct_usage_unit_blocks_drain_and_removal_until_confirmed_exited() {
    let root = tempfile::tempdir().unwrap();
    let (store, legacy_root, passwd, cgroup_root) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let unit = "cowboy-usage-deadbeef1234.service";
    let dir = store.account_control_dir(&account);
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("usage-unit.json"),
        serde_json::json!({ "schema": 1, "unit": unit }).to_string(),
    )
    .unwrap();

    let active_store = store.with_legacy_sandbox_env(LegacySandboxEnv {
        root: legacy_root,
        passwd,
        systemctl: Some(std::sync::Arc::new(move |args| {
            if args.contains(&"show") {
                Ok(ok_output(&format!(
                    "Id={unit}\nLoadState=loaded\nActiveState=active\nJob=\nControlGroup=\n"
                )))
            } else {
                Ok(ok_output(""))
            }
        })),
        cgroup_root: Some(cgroup_root.clone()),
    });
    // R2-H2: Active transient usage unit fails closed on drain AND removal.
    assert!(
        active_store
            .cancel_and_drain_native_usage(&account)
            .await
            .is_err()
    );
    let req = AccountRemoveRequest {
        operation_id: "op-remove-usage".into(),
        provider_id: "antigravity".into(),
        account_id: account.clone(),
    };
    active_store.fence_for_removal(&req).unwrap();
    assert!(active_store.account_sandbox_remove(&req).is_err());

    // R3-H8: Even when `show` reports `not-found` with empty `ControlGroup=`,
    // a populated residual cgroup at `<app.slice>/<unit>` still fails closed!
    let residual_cg = cgroup_root
        .join("user.slice/user-1000.slice/user@1000.service/app.slice")
        .join(unit);
    fs::create_dir_all(&residual_cg).unwrap();
    fs::write(residual_cg.join("cgroup.events"), "populated 1\n").unwrap();
    fs::write(residual_cg.join("cgroup.procs"), "4242\n").unwrap();
    assert!(store.cancel_and_drain_native_usage(&account).await.is_err());
    assert!(dir.join("usage-unit.json").exists());
    fs::write(residual_cg.join("cgroup.events"), "populated 0\n").unwrap();
    fs::write(residual_cg.join("cgroup.procs"), "").unwrap();

    // R3-H4: A live `launcher_owner` (`ProcessOwner::current()`) prevents clearing
    // `usage-unit.json` even when `show` reports `not-found` and cgroup is empty!
    let live_owner = crate::cgroup::ProcessOwner::current().unwrap();
    fs::write(
        dir.join("usage-unit.json"),
        serde_json::json!({
            "schema": 1,
            "unit": unit,
            "cgroup": format!("/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}"),
            "launcher_owner": live_owner,
        })
        .to_string(),
    )
    .unwrap();
    assert!(store.cancel_and_drain_native_usage(&account).await.is_err());
    assert!(dir.join("usage-unit.json").exists());

    // Once distinct launcher has exited and unit + bound cgroup are empty, drain clears
    // `usage-unit.json` and removal succeeds.
    let mut dead_owner = live_owner;
    dead_owner.start = dead_owner.start.wrapping_add(1);
    fs::write(
        dir.join("usage-unit.json"),
        serde_json::json!({
            "schema": 1,
            "unit": unit,
            "cgroup": format!("/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}"),
            "launcher_owner": dead_owner,
        })
        .to_string(),
    )
    .unwrap();
    store.cancel_and_drain_native_usage(&account).await.unwrap();
    assert!(!dir.join("usage-unit.json").exists());
    let removed = store.account_sandbox_remove(&req).unwrap();
    assert!(removed.home_removed && removed.user_removed);
}

#[tokio::test]
async fn same_boot_direct_usage_unit_recovers_while_daemon_alive_when_containment_exited() {
    use std::os::unix::fs::MetadataExt as _;
    let Ok(root_stat) = std::fs::metadata("/sys/fs/cgroup") else {
        return;
    };
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let unit = "cowboy-usage-r4f8deadbeef.service";
    let dir = store.account_control_dir(&account);
    fs::create_dir_all(&dir).unwrap();
    let live_daemon = crate::cgroup::ProcessOwner::current().unwrap();
    let containment = crate::cgroup::ContainmentIdentity {
        owner: live_daemon.clone(),
        directory: std::path::PathBuf::from(format!(
            "/sys/fs/cgroup/agent-contained-{}",
            uuid::Uuid::new_v4()
        )),
        device: root_stat.dev(),
        inode: 999_999,
        root_inode: Some(root_stat.ino()),
    };
    fs::write(
        dir.join("usage-unit.json"),
        serde_json::json!({
            "schema": 1,
            "unit": unit,
            "cgroup": format!("/user.slice/user-1000.slice/user@1000.service/app.slice/{unit}"),
            "launcher_owner": live_daemon,
            "launcher_containment": containment,
        })
        .to_string(),
    )
    .unwrap();
    // R5-M6: While a live usage collector holds the account observation lock,
    // non-blocking purge recovery returns Ok(false) and leaves usage-unit.json intact.
    let held_obs = store
        .for_account(&account)
        .unwrap()
        .native_observation_guard()
        .await;
    assert!(
        !store
            .try_reconcile_direct_usage_unit_if_idle(&account)
            .await
            .unwrap()
    );
    assert!(dir.join("usage-unit.json").exists());
    drop(held_obs);

    // Once idle, purge recovery reconciles and clears usage-unit.json on the same boot!
    assert!(
        store
            .try_reconcile_direct_usage_unit_if_idle(&account)
            .await
            .unwrap()
    );
    assert!(
        !dir.join("usage-unit.json").exists(),
        "R4-F8 / R5-M6: same-boot purge recovery must clear usage-unit.json once containment is gone"
    );
}

#[tokio::test]
async fn release_systemd_launch_token_refuses_fenced_named_account() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let account: ProviderAccountId = uuid::Uuid::new_v4().to_string().try_into().unwrap();
    let launch_req: crate::runtime_wire::StartSession = serde_json::from_value(serde_json::json!({
        "session_id": "sess-gate-r2",
        "provider": "antigravity",
        "provider_account_id": account.as_str(),
        "provider_version": "0.2.44",
        "provider_generation_digest": "sha256:4e4bf3eb",
        "provider_auth_generation": 1,
        "cwd": "/tmp",
        "generation": "gen-1"
    }))
    .unwrap();
    let launch_id = store.begin_bound_account_worker(&launch_req).unwrap();
    let unit = "cowboy-worker-test.service";
    store
        .bind_account_worker_systemd(
            "sess-gate-r2",
            &account,
            launch_id,
            crate::machine_plugins::SystemdWorker {
                unit: unit.into(),
                invocation: uuid::Uuid::new_v4(),
                boot: fs::read_to_string("/proc/sys/kernel/random/boot_id")
                    .unwrap()
                    .trim()
                    .parse()
                    .unwrap(),
                cgroup: "/user.slice/cowboy-worker-test.service".into(),
            },
        )
        .unwrap();
    store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-stop-gate".into(),
            provider_id: "antigravity".into(),
            account_id: account,
            action: AccountFenceAction::Stop,
            revision: Some(1),
        })
        .unwrap();
    let mut child = tokio::process::Command::new("true")
        .stdin(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let stdin = child.stdin.take().unwrap();
    // R2-M1: Fenced account is refused under `auth_candidates` before writing launch token.
    let err = store
        .release_systemd_launch_token("sess-gate-r2", unit, launch_id, stdin)
        .unwrap_err()
        .to_string();
    assert!(err.contains("fenced"), "{err}");
}

#[test]
fn phase3b_named_claude_account_fences_enforce_stop_and_admit_without_legacy_sandbox() {
    let dir = tempfile::tempdir().unwrap();
    let store = MachinePluginStore::new_for_account_fence_test(dir.path());
    let account: ProviderAccountId = "22222222-2222-4222-8222-222222222222".parse().unwrap();
    let scoped = store.for_account(&account).unwrap();

    // Named Claude account starts unfenced and ignores legacy Antigravity metadata.
    scoped.ensure_account_not_fenced("claude-code").unwrap();
    let stop = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-claude-stop-1".into(),
            provider_id: "claude-code".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Stop,
            revision: Some(1),
        })
        .unwrap();
    assert_eq!(stop.fence_epoch, Some(1));
    assert!(scoped.ensure_account_not_fenced("claude-code").is_err());

    let admit = store
        .account_sandbox_fence(&AccountFenceRequest {
            operation_id: "op-claude-admit-2".into(),
            provider_id: "claude-code".into(),
            account_id: account.clone(),
            action: AccountFenceAction::Admit,
            revision: Some(2),
        })
        .unwrap();
    assert_eq!(admit.fence_epoch, Some(2));
    scoped.ensure_account_not_fenced("claude-code").unwrap();

    // Default account and non-account-controlled providers remain refused.
    assert!(
        store
            .account_sandbox_fence(&AccountFenceRequest {
                operation_id: "op-codex-stop".into(),
                provider_id: "codex".into(),
                account_id: account,
                action: AccountFenceAction::Stop,
                revision: Some(1),
            })
            .is_err()
    );
}

#[tokio::test]
async fn machine_floor_wrapped_entrypoint_keeps_home_until_service_exit() {
    use crate::machine_floor::{TEST_ADMITTED_VENDOR, process::TEST_RUNNER};
    use crate::machine_plugins::runtime_probe::{INSTALL_PROVIDER, probe_provider_runtime};
    for residual in [false, true] {
        let root = tempfile::tempdir().unwrap();
        let (store, _, _, cgroups) = clean_store(root.path());
        let runner = root.path().join("systemd-run");
        let launcher = root.path().join("probe");
        let report = root.path().join("home");
        let slice = cgroups.join("user.slice/user-1000.slice/user@1000.service/app.slice");
        // Simulate the user manager. The client exits successfully in both cases.
        fs::write(&runner,format!(r#"#!/bin/sh
set -eu
test "$1" = --same-dir
shift
unit=$(echo "$1" | cut -d= -f2)
if {residual}; then
  mkdir -p '{slice}'/"$unit"
  echo 'populated 1' > '{slice}'/"$unit"/cgroup.events
fi
while [ "$1" != -- ]; do shift; done
test "$3" = __matrix-floor-exec
case "$4" in *HOME*XDG_CACHE_HOME*XDG_CONFIG_HOME*XDG_DATA_HOME*XDG_STATE_HOME*) ;; *) exit 2 ;; esac
shift 4
exec "$@"
"#,slice=slice.display())).unwrap();
        fs::write(
            &launcher,
            format!(
                r#"#!/bin/sh
set -eu
test "$1" = --version
test "$PWD" = "$HOME"
test "$TMPDIR" = "$HOME"
test "$XDG_CONFIG_HOME" = "$HOME/.config"
test "$XDG_CACHE_HOME" = "$HOME/.cache"
test "$XDG_DATA_HOME" = "$HOME/.local/share"
test "$XDG_STATE_HOME" = "$HOME/.local/state"
test "$(stat -c %a "$HOME")" = 700
printf %s "$HOME" > '{}'
"#,
                report.display()
            ),
        )
        .unwrap();
        for executable in [&runner, &launcher] {
            fs::set_permissions(executable, fs::Permissions::from_mode(0o700)).unwrap();
        }
        let runtime = package(include_str!(
            "../../../../plugins/antigravity/provider.json"
        ))
        .manifest
        .runtime;
        let probe = probe_provider_runtime(&runtime, &launcher);
        let probe = INSTALL_PROVIDER.scope(("antigravity".into(), store.auth_base.clone()), probe);
        let probe = TEST_ADMITTED_VENDOR.scope("antigravity", probe);
        let probe = TEST_RUNNER.scope(runner.to_string_lossy().into_owned(), probe);
        let result = TEST_FLOOR_ENV
            .scope((*store.legacy_sandbox).clone(), probe)
            .await;
        let home = PathBuf::from(fs::read_to_string(report).unwrap());
        assert_eq!(home.parent(), Some(store.auth_base.as_path()));
        if residual {
            assert!(result.unwrap_err().to_string().contains("still populated"));
            assert!(home.exists());
            fs::remove_dir_all(slice).unwrap();
            tokio::time::timeout(Duration::from_secs(5), async {
                while home.exists() {
                    tokio::time::sleep(Duration::from_millis(25)).await;
                }
            })
            .await
            .unwrap();
        } else {
            result.unwrap();
            assert!(!home.exists());
        }
    }
}

#[tokio::test]
async fn machine_floor_cancelled_probe_retains_home_while_stop_is_unconfirmed() {
    let root = tempfile::tempdir().unwrap();
    let (store, _, _, _) = clean_store(root.path());
    let mut env = (*store.legacy_sandbox).clone();
    let systemctl = env.systemctl.take().unwrap();
    let blocked = root.path().join("blocked");
    let attempted = root.path().join("queried");
    fs::write(&blocked, "").unwrap();
    let (flag, notice) = (blocked.clone(), attempted.clone());
    env.systemctl = Some(std::sync::Arc::new(move |args| {
        if args.contains(&"show")
            && args.last() != Some(&systemd::DIRECT_USER_UNIT_SLICE)
            && flag.exists()
        {
            fs::write(&notice, "")?;
            anyhow::bail!("service exit unavailable");
        }
        systemctl(args)
    }));
    let home = store.auth_base.join("cancelled-probe");
    fs::create_dir(&home).unwrap();
    let unit = FloorUnit::prepare_in("cowboy-auth-floor-cancel.service".into(), env)
        .unwrap()
        .retain_home(std::sync::Arc::new(StagedProbeHome(home.clone())));
    let task = tokio::spawn(async move {
        let _guard = unit;
        std::future::pending::<()>().await;
    });
    task.abort();
    assert!(task.await.unwrap_err().is_cancelled());
    tokio::time::timeout(Duration::from_secs(6), async {
        while !attempted.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
        assert!(home.exists());
        fs::remove_file(blocked).unwrap();
        while home.exists() {
            tokio::time::sleep(Duration::from_millis(20)).await;
        }
    })
    .await
    .unwrap();
}
