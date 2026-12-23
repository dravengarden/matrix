//! Which Machines, workspace and Provider an Automation gets, decided from the
//! enrolled Machines alone. The caller checks their keys in between.
use super::validate_phase_1a_placement;
use crate::automations::spec::{AutomationSpecV1, ExecutionProfile, WorkspaceMode};
use crate::store::MachineRecord;

type Refusal = (&'static str, String);

pub(super) fn execution_machine<'a>(
    machines: &'a [MachineRecord],
    spec: &AutomationSpecV1,
) -> Result<&'a MachineRecord, Refusal> {
    enrolled(machines, spec.target.machine.trim(), "Execution")
}

/// The requested Machine, or the execution Machine.
pub(super) fn runtime_machine<'a>(
    machines: &'a [MachineRecord],
    execution: &str,
    requested: Option<&str>,
) -> Result<&'a MachineRecord, Refusal> {
    let runtime = requested
        .map(str::trim)
        .filter(|id| !id.is_empty())
        .unwrap_or(execution);
    validate_phase_1a_placement(execution, runtime)?;
    enrolled(machines, runtime, "Runtime")
}

fn enrolled<'a>(
    machines: &'a [MachineRecord],
    id: &str,
    role: &str,
) -> Result<&'a MachineRecord, Refusal> {
    machines
        .iter()
        .find(|machine| machine.id == id && !machine.revoked)
        .ok_or_else(|| {
            (
                "machine_not_enrolled",
                format!("{role} Machine `{id}` is not enrolled or has been revoked"),
            )
        })
}

pub(super) struct Target {
    pub(super) workspace_id: String,
    pub(super) workspace_canonical_path: String,
    pub(super) provider_id: String,
}

/// `check_trusted` is asked only for a trusted unattended execution.
pub(super) fn target(
    spec: &AutomationSpecV1,
    execution: &MachineRecord,
    runtime: &MachineRecord,
    check_trusted: impl FnOnce() -> Result<(), &'static str>,
) -> Result<Target, Refusal> {
    if spec.agent.execution_profile == ExecutionProfile::TrustedUnattended
        && let Err(code) = check_trusted()
    {
        return Err((
            code,
            "Colocated trusted_unattended execution requires explicit host flag --allow-colocated-trusted-unattended".into(),
        ));
    }
    // Resolve workspace strictly from execution Machine's advertised inventory.
    let (workspace_id, workspace_canonical_path) =
        resolve_workspace_for_placement(spec, execution, &execution.id)?;
    // Resolve exact unattended-eligible Provider before approval (`auto` -> concrete id).
    let provider_id = resolve_eligible_provider(spec, runtime)?;
    Ok(Target {
        workspace_id,
        workspace_canonical_path,
        provider_id,
    })
}

fn resolve_workspace_for_placement(
    spec: &AutomationSpecV1,
    exec_machine: &MachineRecord,
    exec_id: &str,
) -> Result<(String, String), Refusal> {
    if spec.target.workspace.mode == WorkspaceMode::ContextOnly {
        return Ok((String::new(), String::new()));
    }
    let project = spec
        .target
        .workspace
        .project
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .ok_or_else(|| {
            (
                "missing_project",
                "Workspace mode requires an enrolled `target.workspace.project`".into(),
            )
        })?;
    let workspaces: Vec<crate::machine_protocol::MachineWorkspace> = exec_machine
        .inventory
        .get("workspaces")
        .cloned()
        .and_then(|v| serde_json::from_value(v).ok())
        .unwrap_or_default();
    let ws = workspaces
        .iter()
        .find(|w| w.id == project || w.display_name == project)
        .ok_or_else(|| {
            (
                "workspace_not_enrolled",
                format!("Workspace `{project}` is not enrolled on Machine `{exec_id}`"),
            )
        })?;
    if ws.canonical_path.trim().is_empty() || ws.canonical_path.contains('\0') {
        return Err((
            "workspace_not_enrolled",
            format!("Workspace `{project}` on Machine `{exec_id}` has an invalid root path"),
        ));
    }
    Ok((ws.id.clone(), ws.canonical_path.clone()))
}

fn resolve_eligible_provider(
    spec: &AutomationSpecV1,
    runtime_machine: &MachineRecord,
) -> Result<String, Refusal> {
    let installed_ids: Vec<String> = runtime_machine
        .inventory
        .get("plugins")
        .and_then(serde_json::Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("id")
                        .or_else(|| item.get("provider_id"))
                        .and_then(serde_json::Value::as_str)
                        .map(str::to_owned)
                })
                .collect()
        })
        .unwrap_or_default();

    match spec.agent.provider.as_str() {
        "codex" | "claude-code" => {
            if !installed_ids.is_empty()
                && !installed_ids.iter().any(|id| id == &spec.agent.provider)
            {
                return Err((
                    "provider_not_installed",
                    format!(
                        "Provider `{}` is not installed on runtime Machine `{}`",
                        spec.agent.provider, runtime_machine.id
                    ),
                ));
            }
            Ok(spec.agent.provider.clone())
        }
        "auto" => {
            for candidate in ["codex", "claude-code"] {
                if installed_ids.is_empty() || installed_ids.iter().any(|id| id == candidate) {
                    return Ok(candidate.to_owned());
                }
            }
            Err((
                "no_eligible_provider_installed",
                format!(
                    "No unattended-eligible Provider (codex, claude-code) is installed on runtime Machine `{}`",
                    runtime_machine.id
                ),
            ))
        }
        "antigravity" => Err((
            "provider_not_eligible_for_automation",
            "Antigravity is not eligible for unattended Automations".into(),
        )),
        other => Err((
            "unsupported_provider",
            format!("Unsupported Automation Provider `{other}`"),
        )),
    }
}

#[cfg(test)]
#[path = "placement_old_rule.rs"]
mod old_rule;
