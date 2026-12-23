//! The resolution as it stood in one function, with its reads as arguments,
//! compared on random inputs.
use super::super::placement_tests::{Rng, some_machines, spec};
use super::*;
use std::cell::RefCell;

type Resolved = (String, String, String, String, String);

fn old(
    machines: &[MachineRecord],
    spec: &AutomationSpecV1,
    requested_runtime_machine_id: Option<&str>,
    fingerprint: impl Fn(&str) -> Result<(), &'static str>,
    check_trusted_unattended_placement: impl Fn(&str, &str) -> Result<(), &'static str>,
) -> Result<Resolved, Refusal> {
    let exec_id = spec.target.machine.trim().to_owned();
    let exec_machine = machines
        .iter()
        .find(|m| m.id == exec_id && !m.revoked)
        .ok_or_else(|| {
            (
                "machine_not_enrolled",
                format!("Execution Machine `{exec_id}` is not enrolled or has been revoked"),
            )
        })?;
    fingerprint(&exec_id).map_err(|code| (code, "execution".into()))?;
    let runtime_id = requested_runtime_machine_id
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or(&exec_id)
        .to_owned();
    validate_phase_1a_placement(&exec_id, &runtime_id)?;
    let runtime_machine = machines
        .iter()
        .find(|m| m.id == runtime_id && !m.revoked)
        .ok_or_else(|| {
            (
                "machine_not_enrolled",
                format!("Runtime Machine `{runtime_id}` is not enrolled or has been revoked"),
            )
        })?;
    fingerprint(&runtime_id).map_err(|code| (code, "runtime".into()))?;
    if spec.agent.execution_profile == ExecutionProfile::TrustedUnattended
        && let Err(code) = check_trusted_unattended_placement(&exec_id, &runtime_id)
    {
        return Err((
            code,
            "Colocated trusted_unattended execution requires explicit host flag --allow-colocated-trusted-unattended".into(),
        ));
    }
    let (workspace, path) = resolve_workspace_for_placement(spec, exec_machine, &exec_id)?;
    let provider = resolve_eligible_provider(spec, runtime_machine)?;
    Ok((exec_id, runtime_id, workspace, path, provider))
}

fn new(
    machines: &[MachineRecord],
    spec: &AutomationSpecV1,
    requested: Option<&str>,
    fingerprint: impl Fn(&str) -> Result<(), &'static str>,
    check_trusted: impl Fn(&str, &str) -> Result<(), &'static str>,
) -> Result<Resolved, Refusal> {
    let execution = execution_machine(machines, spec)?;
    fingerprint(&execution.id).map_err(|code| (code, "execution".into()))?;
    let runtime = runtime_machine(machines, &execution.id, requested)?;
    fingerprint(&runtime.id).map_err(|code| (code, "runtime".into()))?;
    let target = target(spec, execution, runtime, || {
        check_trusted(&execution.id, &runtime.id)
    })?;
    Ok((
        execution.id.clone(),
        runtime.id.clone(),
        target.workspace_id,
        target.workspace_canonical_path,
        target.provider_id,
    ))
}

#[test]
fn an_automation_is_placed_and_read_for_as_before() {
    let mut rng = Rng(42);
    for _ in 0..200_000 {
        let machines = some_machines(&mut rng, 5);
        let spec = spec(&mut rng);
        let requested = rng.requested();
        let (unkeyed, colocated) = (rng.of(&["", "", "falcon", "hawk"]), rng.below(2) > 0);
        let decide = |before: bool| {
            let reads = RefCell::new(Vec::new());
            let fingerprint = |id: &str| {
                reads.borrow_mut().push(format!("key {id}"));
                if id == unkeyed {
                    Err("machine_fingerprint_missing")
                } else {
                    Ok(())
                }
            };
            let trusted = |execution: &str, runtime: &str| {
                reads
                    .borrow_mut()
                    .push(format!("trusted {execution} {runtime}"));
                if colocated {
                    Err("colocated_trusted_unattended_refused")
                } else {
                    Ok(())
                }
            };
            let answer = if before {
                old(&machines, &spec, requested, fingerprint, trusted)
            } else {
                new(&machines, &spec, requested, fingerprint, trusted)
            };
            (answer, reads.into_inner())
        };
        assert_eq!(decide(false), decide(true));
    }
}
