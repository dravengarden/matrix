//! Fleet convergence for installed Plugins.
//!
//! Every individual step already had a command, but converging a fleet meant
//! reading the Catalog, comparing versions by eye and hand-writing an exact
//! version and digest per Plugin per Machine. That is where a release stops
//! being reproducible: the digest is the whole trust claim, and typing it is
//! the one place to get it wrong. This resolves each target from the Catalog it
//! just read, so no digest is ever authored.
//!
//! It converges to what the Catalog already advertises; it does not publish,
//! sign, or decide what "latest" should be. Publication stays the separate,
//! explicitly authorized act, and this command runs under the same host
//! delegation and the same durable installation transaction as one upgrade
//! submitted by hand.
//!
//! It fails closed. A dry run is the default. A Plugin with reported session
//! leases is skipped, but Machines report zero, so running sessions do not hold
//! an upgrade back; their workers keep the generation they launched. A release
//! that is not `ready`, or that does not declare the Machine's platform, is
//! not a target. An installed version ahead of the Catalog is reported rather
//! than downgraded. Each upgrade gets a deterministic identity, so a retry
//! after a lost response reuses it and the Controller returns the saved result
//! instead of installing twice. The next Machine is attempted only after the
//! previous one's inventory proves it converged.

use crate::machine_convergence::plugin_plan::{
    CatalogRelease, InstalledPlugin, MachinePlan, MachineTarget, RemovalStep, plan_machine,
};
#[cfg(test)]
use crate::machine_convergence::plugin_plan::{
    ConvergeStep, StepKind, SupportedPlatform, compare_versions, latest_ready, operation_id,
};
use anyhow::{Context as _, Result, bail, ensure};
use serde::Serialize;
use serde_json::{Value, json};
use std::collections::BTreeSet;
use std::time::Duration;

/// How long an applied run waits for the Machine's own inventory report to
/// show what this run's completed transactions changed. An install response is
/// written when the durable transaction completes; the inventory the
/// Controller serves is the Machine's next report, which lands moments later.
/// Reading it once let the last Plugin of a run look unconverged and stop the
/// rollout although its installation had completed.
const REPORT_SETTLE: Duration = Duration::from_secs(30);
const REPORT_POLL: Duration = Duration::from_millis(500);

// Unreachable Machines are rollout observations, not Plugin planning
// decisions. Preserve their existing JSON shape without inventing SkipReasons.
#[derive(Debug, Clone, Serialize)]
pub(super) struct SkippedMachine {
    pub plugin: String,
    pub reason: String,
}

/// Order the fleet. An explicit `--machine` list is the rollout order and its
/// first entry is the canary; without one, every connected Machine converges
/// in registry order.
#[must_use]
pub(super) fn rollout_order(
    machines: &[MachineTarget],
    requested: &[String],
) -> (Vec<MachineTarget>, Vec<SkippedMachine>) {
    let mut ordered = Vec::new();
    let mut skipped = Vec::new();
    if requested.is_empty() {
        for machine in machines {
            if machine.connected {
                ordered.push(machine.clone());
            } else {
                skipped.push(SkippedMachine {
                    plugin: machine.id.clone(),
                    reason: "Machine is not connected".to_owned(),
                });
            }
        }
        return (ordered, skipped);
    }
    for id in requested {
        match machines.iter().find(|machine| machine.id == *id) {
            Some(machine) if machine.connected => ordered.push(machine.clone()),
            Some(_) => skipped.push(SkippedMachine {
                plugin: id.clone(),
                reason: "Machine is not connected".to_owned(),
            }),
            None => skipped.push(SkippedMachine {
                plugin: id.clone(),
                reason: "no such registered Machine".to_owned(),
            }),
        }
    }
    (ordered, skipped)
}

pub(super) async fn read_json(
    client: &reqwest::Client,
    method: reqwest::Method,
    segments: &[&str],
    body: Option<Value>,
) -> Result<(u16, Value)> {
    let mut url = reqwest::Url::parse("http://localhost/v1/")?;
    {
        let mut path = url
            .path_segments_mut()
            .map_err(|()| anyhow::anyhow!("invalid local endpoint"))?;
        path.pop_if_empty();
        for segment in segments {
            path.push(segment);
        }
    }
    let mut request = client.request(method, url);
    if let Some(body) = body {
        request = request.json(&body);
    }
    let mut response = request.send().await.context(
        "local Operator request failed; inspect the original operation before retrying a write",
    )?;
    let status = response.status().as_u16();
    let mut bytes = Vec::new();
    while let Some(chunk) = response.chunk().await.context(
        "local Operator response was interrupted; inspect the original operation before retrying a write",
    )? {
        ensure!(
            bytes.len() + chunk.len() <= 4 * 1024 * 1024,
            "local Operator response exceeds limit"
        );
        bytes.extend_from_slice(&chunk);
    }
    let data: Value = if bytes.is_empty() {
        Value::Null
    } else {
        serde_json::from_slice(&bytes)
            .unwrap_or_else(|_| Value::String(String::from_utf8_lossy(&bytes).into_owned()))
    };
    Ok((status, data))
}

fn decode<T: serde::de::DeserializeOwned>(value: Value, what: &str) -> Result<Vec<T>> {
    serde_json::from_value(value).with_context(|| format!("reading {what}"))
}

async fn catalog(client: &reqwest::Client) -> Result<Vec<CatalogRelease>> {
    let (status, data) = read_json(client, reqwest::Method::GET, &["plugins"], None).await?;
    ensure!(status == 200, "reading the Catalog returned HTTP {status}");
    decode(
        data.get("plugins").cloned().unwrap_or(Value::Null),
        "the Catalog",
    )
}

async fn machines(client: &reqwest::Client) -> Result<Vec<MachineTarget>> {
    let (status, data) = read_json(client, reqwest::Method::GET, &["machines"], None).await?;
    ensure!(
        status == 200,
        "reading the Machine registry returned HTTP {status}"
    );
    decode(data, "the Machine registry")
}

async fn inventory(client: &reqwest::Client, machine: &str) -> Result<Vec<InstalledPlugin>> {
    let (status, data) = read_json(
        client,
        reqwest::Method::GET,
        &["machines", machine, "plugins"],
        None,
    )
    .await?;
    ensure!(
        status == 200,
        "reading {machine}'s Plugin inventory returned HTTP {status}"
    );
    decode(data, "a Plugin inventory")
}

/// Remove one undeclared Plugin through the same durable transaction a
/// browser confirmation uses. The preview names every session the removal
/// would take with it; automation never confirms past one. A live conversation
/// is not ended to satisfy a list — the Plugin stays until it is idle.
async fn remove(
    client: &reqwest::Client,
    machine: &str,
    removal: &RemovalStep,
) -> Result<serde_json::Value> {
    let (status, preview) = read_json(
        client,
        reqwest::Method::POST,
        &[
            "machines",
            machine,
            "plugins",
            &removal.plugin,
            "uninstall-plan",
        ],
        None,
    )
    .await?;
    if status != 200 {
        return Ok(json!({
            "plugin": removal.plugin,
            "removed": false,
            "http_status": status,
            "detail": preview,
        }));
    }
    let affected = preview
        .get("affected_sessions")
        .and_then(serde_json::Value::as_array)
        .map_or(0, Vec::len);
    if affected > 0 {
        return Ok(json!({
            "plugin": removal.plugin,
            "removed": false,
            "reason": format!("{affected} session(s) would be removed with it"),
        }));
    }
    let Some(plan_id) = preview.get("plan_id").and_then(serde_json::Value::as_str) else {
        return Ok(json!({
            "plugin": removal.plugin,
            "removed": false,
            "reason": "the uninstall preview carried no identity",
        }));
    };
    let (status, data) = read_json(
        client,
        reqwest::Method::POST,
        &["machines", machine, "plugins", &removal.plugin, "uninstall"],
        Some(json!({ "plan_id": plan_id, "confirm_active_sessions": false })),
    )
    .await?;
    Ok(json!({
        "plugin": removal.plugin,
        "version": removal.version,
        "removed": (200..300).contains(&status),
        "http_status": status,
        "detail": data,
    }))
}

/// Converge the requested Machines and report exactly what happened. Returns an
/// error — and therefore a non-zero exit — when an applied run leaves work
/// behind, so an unattended caller cannot read silence as success.
pub(super) async fn run(
    client: &reqwest::Client,
    data_dir: &std::path::Path,
    requested: &[String],
    only: &[String],
    apply: bool,
) -> Result<()> {
    let releases = catalog(client).await?;
    let registry = machines(client).await?;
    let declared = crate::machine_convergence::PluginDesiredSource::new(data_dir).current();
    let (ordered, mut unreachable) = rollout_order(&registry, requested);
    let mut reports = Vec::new();
    let mut stopped_at: Option<String> = None;
    for machine in &ordered {
        if stopped_at.is_some() {
            reports.push(json!({
                "machine": machine.id,
                "attempted": false,
                "reason": "an earlier Machine in this rollout did not converge",
            }));
            continue;
        }
        let installed = inventory(client, &machine.id).await?;
        let membership = declared.value.machine(&machine.id);
        let plan = plan_machine(machine, &releases, &installed, only, membership);
        let mut applied = Vec::new();
        let mut removed = Vec::new();
        for step in &plan.steps {
            if !apply {
                continue;
            }
            let (status, data) = read_json(
                client,
                reqwest::Method::POST,
                &["machines", &machine.id, "plugins", &step.plugin, "install"],
                Some(json!({
                    "version": step.to,
                    "digest": step.digest,
                    "operation_id": step.operation_id,
                })),
            )
            .await?;
            applied.push(json!({
                "kind": step.kind,
                "plugin": step.plugin,
                "from": step.from,
                "to": step.to,
                "operation_id": step.operation_id,
                "http_status": status,
                "detail": data,
            }));
        }
        for removal in &plan.removals {
            if !apply {
                continue;
            }
            removed.push(remove(client, &machine.id, removal).await?);
        }
        let remaining = if apply {
            let completed = completed_plugins(&applied, &removed);
            settled_plan(client, machine, &releases, only, membership, &completed).await?
        } else {
            plan.clone()
        };
        // A failed removal may already have removed its active link. Empty
        // inventory cannot overrule that operation's nonterminal result.
        if apply && (!remaining.steps.is_empty() || removal_failed(&removed)) {
            stopped_at = Some(machine.id.clone());
        }
        reports.push(json!({
            "machine": machine.id,
            "attempted": true,
            "managed": membership.is_some(),
            "planned": plan.steps,
            "applied": applied,
            "planned_removals": plan.removals,
            "removed": removed,
            "skipped": plan.skipped,
            "remaining": remaining
                .steps
                .iter()
                .map(|step| match &step.from {
                    Some(from) => format!("{} {from}→{}", step.plugin, step.to),
                    None => format!("{} install {}", step.plugin, step.to),
                })
                .chain(
                    remaining
                        .removals
                        .iter()
                        .map(|removal| format!("{} remove {}", removal.plugin, removal.version)),
                )
                .collect::<Vec<_>>(),
        }));
    }
    unreachable.sort_by(|left, right| left.plugin.cmp(&right.plugin));
    println!(
        "{}",
        serde_json::to_string_pretty(&json!({
            "schema": 1,
            "applied": apply,
            "machines": reports,
            "unreachable": unreachable,
            "stopped_at": stopped_at,
        }))?
    );
    if let Some(machine) = stopped_at {
        bail!(
            "{machine} did not converge; inspect its receipts before repeating or publishing anything else"
        );
    }
    Ok(())
}

/// Re-read the inventory rather than trusting the submissions: an accepted
/// request and an installed generation are different facts. While everything
/// left is something this run completed, wait a bounded time for the Machine's
/// report instead of declaring the Machine unconverged.
async fn settled_plan(
    client: &reqwest::Client,
    machine: &MachineTarget,
    releases: &[CatalogRelease],
    only: &[String],
    membership: Option<&crate::machine_convergence::MachinePlugins>,
    completed: &BTreeSet<String>,
) -> Result<MachinePlan> {
    let deadline = tokio::time::Instant::now() + REPORT_SETTLE;
    loop {
        let installed = inventory(client, &machine.id).await?;
        let remaining = plan_machine(machine, releases, &installed, only, membership);
        if !awaiting_report(&remaining, completed) || tokio::time::Instant::now() >= deadline {
            return Ok(remaining);
        }
        tokio::time::sleep(REPORT_POLL).await;
    }
}

/// Plugins whose submission completed in this run: an installation answered
/// with success, or a removal reported itself removed.
fn completed_plugins(applied: &[Value], removed: &[Value]) -> BTreeSet<String> {
    let installed = applied.iter().filter(|step| {
        step.get("http_status")
            .and_then(Value::as_u64)
            .is_some_and(|status| (200..300).contains(&status))
    });
    let uninstalled = removed
        .iter()
        .filter(|result| result.get("removed").and_then(Value::as_bool) == Some(true));
    installed
        .chain(uninstalled)
        .filter_map(|result| result.get("plugin").and_then(Value::as_str))
        .map(str::to_owned)
        .collect()
}

/// Whether the re-read only lags the Machine's report: something is left and
/// every part of it completed in this run. A refused, unknown or unsubmitted
/// step never appears by waiting, so it ends the wait at once.
fn awaiting_report(remaining: &MachinePlan, completed: &BTreeSet<String>) -> bool {
    let mut left = remaining
        .steps
        .iter()
        .map(|step| &step.plugin)
        .chain(remaining.removals.iter().map(|removal| &removal.plugin))
        .peekable();
    left.peek().is_some() && left.all(|plugin| completed.contains(plugin))
}

fn removal_failed(results: &[Value]) -> bool {
    results
        .iter()
        .any(|result| result.get("removed").and_then(Value::as_bool) != Some(true))
}

#[cfg(test)]
mod tests;
