//! Freeze mandatory MCP metadata before the adapter starts. The session-level
//! descriptor may be rewritten by another launch; this worker owns its copy.
use anyhow::{Context as _, Result, ensure};
use std::io::Write as _;

pub(super) fn configure(
    args: &super::WorkerArgs,
    prepared: &crate::provider::PreparedLaunch,
    spec: &mut crate::provider::LaunchSpec,
) -> Result<Option<tempfile::NamedTempFile>> {
    // Reserved launch descriptors must never be inherited from a parent process.
    spec.package_remove_env
        .insert(crate::worker_execution::DESCRIPTOR_ENV.to_owned());
    spec.package_remove_env
        .insert(super::startup_gate::LAUNCH_ENV.to_owned());
    // Retained workers/Machines supply the trusted legacy context and
    // descriptor. Ambient aliases must not shadow those launch grants.
    spec.package_remove_env.extend([
        "MATRIX_CALL_CONTEXT".to_owned(),
        "MATRIX_SESSION_EXTENSIONS".to_owned(),
    ]);
    let file = freeze(args, prepared.mcp_bindings)?;
    if let Some(file) = &file {
        spec.env.insert(
            "COWBOY_SESSION_EXTENSIONS".into(),
            file.path().display().to_string(),
        );
    }
    Ok(file)
}

pub(super) fn freeze(
    args: &super::WorkerArgs,
    capable: bool,
) -> Result<Option<tempfile::NamedTempFile>> {
    let Some(plan) = &args.mcp_plan else {
        return Ok(None);
    };
    ensure!(
        accepts_mcp(args, capable),
        "MCP requires a capable ordinary worker"
    );
    let path = std::env::var_os("MATRIX_SESSION_EXTENSIONS")
        .or_else(|| std::env::var_os("COWBOY_SESSION_EXTENSIONS"))
        .context("required MCP descriptor missing")?;
    snapshot(plan, std::path::Path::new(&path)).map(Some)
}

fn accepts_mcp(args: &super::WorkerArgs, capable: bool) -> bool {
    capable
        && !args.system
        // No execution binding is an ordinary local session: the Machine has
        // already checked that this Provider generation mounts the plan there.
        && args.execution_binding.as_ref().is_none_or(|binding| {
            if binding.is_colocated() {
                binding.colocated().is_some_and(|colocated| {
                    colocated.accepts_launch(
                        &args.provider,
                        &args.session_id,
                        &args.provider_account_id,
                        &args.cwd.display().to_string(),
                    )
                })
            } else {
                binding
                    .decode()
                    .is_ok_and(|binding| binding.managed.is_none())
            }
        })
}

fn snapshot(
    plan: &crate::mcp_binding::NativeLaunchPlan,
    path: &std::path::Path,
) -> Result<tempfile::NamedTempFile> {
    plan.validate()?;
    let bytes = crate::logs::storage::private_read(path, 65536)?;
    let value: serde_json::Value = serde_json::from_slice(&bytes)?;
    ensure!(
        value.get("mcp") == Some(&serde_json::to_value(plan)?),
        "MCP descriptor differs from launch"
    );
    let mut file = tempfile::Builder::new()
        .prefix("cowboy-worker-mcp-")
        .tempfile()?;
    file.write_all(&bytes)?;
    file.as_file().sync_all()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::execution_environment::ColocatedWorkspaceMode;
    use serde_json::json;
    use std::os::unix::fs::PermissionsExt as _;

    #[test]
    fn colocated_mcp_freeze_admits_only_finalized_matching_ordinary_workers() {
        assert_colocated_mcp_admission(ColocatedWorkspaceMode::Worktree);
    }

    #[test]
    fn colocated_in_place_mcp_freeze_requires_matching_ordinary_binding() {
        assert_colocated_mcp_admission(ColocatedWorkspaceMode::InPlaceNonGit);
    }

    fn assert_colocated_mcp_admission(mode: ColocatedWorkspaceMode) {
        use crate::execution_environment::ExecutionBinding;
        let mut args = super::super::execution_launch::colocated_worker_args(mode);
        args.mcp_plan = Some(Box::new(serde_json::from_value(json!({
            "schema":1,"command":"/local/bin/cowboy","bindings":[{"name":"suger","descriptor":"/private/binding.json"}]
        })).unwrap()));
        assert!(accepts_mcp(&args, true));
        assert!(!accepts_mcp(&args, false));
        assert!(freeze(&args, false).is_err());
        for fault in [
            "pending",
            "account",
            "cwd",
            "session",
            "provider",
            "system",
            "mode",
            "workspace",
        ] {
            let mut changed = super::super::execution_launch::colocated_worker_args(mode);
            changed.mcp_plan = args.mcp_plan.clone();
            match fault {
                "pending" => {
                    let pending = changed
                        .execution_binding
                        .as_ref()
                        .unwrap()
                        .colocated()
                        .unwrap()
                        .pending;
                    changed.execution_binding = Some(ExecutionBinding::from_record(json!(pending)));
                }
                "account" => changed.provider_account_id = Default::default(),
                "cwd" => {
                    changed.cwd = if mode.is_worktree() {
                        "/source/repo"
                    } else {
                        "/worktrees/s"
                    }
                    .into()
                }
                "session" => changed.session_id = "other".into(),
                "provider" => changed.provider = "codex".into(),
                "system" => changed.system = true,
                "mode" | "workspace" => {
                    let mut record = changed.execution_binding.as_ref().unwrap().record().clone();
                    if fault == "mode" {
                        record["mode"] = json!(if mode.is_worktree() {
                            "in_place_non_git"
                        } else {
                            "worktree"
                        });
                    } else {
                        record["workspace"]["worktree_id"] = json!("foreign");
                    }
                    changed.execution_binding = Some(ExecutionBinding::from_record(record));
                }
                _ => unreachable!(),
            }
            assert!(!accepts_mcp(&changed, true), "{fault}");
            assert!(freeze(&changed, true).is_err(), "{fault}");
        }
        // A local session has no execution binding to match.
        let mut local = super::super::execution_launch::colocated_worker_args(mode);
        local.mcp_plan = args.mcp_plan.clone();
        local.execution_binding = None;
        assert!(accepts_mcp(&local, true));
        assert!(!accepts_mcp(&local, false));
        local.system = true;
        assert!(!accepts_mcp(&local, true));
        // The existing split ordinary worker path is still admitted, but
        // a managed split worker cannot receive the plan.
        let mut split = crate::execution_environment::fixture().decode().unwrap();
        args.execution_binding = Some(ExecutionBinding::from_record(json!(split)));
        assert!(accepts_mcp(&args, true));
        split.managed = Some(crate::execution_environment::ManagedBindingV1 {
            parent_session_id: "managed-parent".into(),
            profile: cowboy_provider_sdk::ManagedRuntimeProfile::ReadOnlyV1,
        });
        args.execution_binding = Some(ExecutionBinding::from_record(json!(split)));
        assert!(!accepts_mcp(&args, true));
    }

    #[test]
    fn mandatory_plan_is_private_exact_and_frozen_for_the_worker() {
        let root = tempfile::tempdir().unwrap();
        let path = root.path().join("extensions.json");
        let plan: crate::mcp_binding::NativeLaunchPlan = serde_json::from_value(json!({"schema":1,"command":"/nix/store/fixture/bin/cowboy","bindings":[{"name":"suger","descriptor":"/private/binding.json"}]})).unwrap();
        let value = json!({"schema":1,"mcp":plan,"memory":null});
        std::fs::write(&path, serde_json::to_vec(&value).unwrap()).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600)).unwrap();
        let file = snapshot(&plan, &path).unwrap();
        assert_eq!(
            std::fs::metadata(file.path()).unwrap().permissions().mode() & 0o777,
            0o600
        );
        std::fs::write(&path, b"{}").unwrap();
        assert!(snapshot(&plan, &path).is_err());
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&std::fs::read(file.path()).unwrap())
                .unwrap(),
            value
        );
        let frozen = file.path().to_owned();
        drop(file);
        assert!(!frozen.exists());
    }
}
