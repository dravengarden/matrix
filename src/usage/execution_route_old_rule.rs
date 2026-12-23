//! The rule as it stood in the service, compared on random inputs.
use super::super::*;
use super::{MACHINES, OPERATIONS, PLUGINS, Rng, host, installed, shown};
use std::cell::RefCell;

/// The rule with its reads as arguments.
#[allow(clippy::too_many_lines)]
fn old_route(
    released_hosts: &[ActivatedHostPlugin],
    preferred_machine: Option<String>,
    operation: PluginHostOperation,
    bootstrap_admitted: impl FnOnce() -> bool,
    connected_plugin_inventory: impl FnOnce() -> Vec<ConnectedPluginInventory>,
    allows_vendor_request: impl Fn(&str, &str) -> bool,
) -> PluginCommandRoute {
    if released_hosts.is_empty() {
        let admitted = preferred_machine.is_none() && bootstrap_admitted();
        return if admitted {
            PluginCommandRoute::Bootstrap
        } else {
            PluginCommandRoute::Unavailable(
                "Usage Machine policy requires a released Plugin host".to_owned(),
            )
        };
    }
    let hosts = released_hosts
        .iter()
        .filter(|host| {
            host.usage.as_ref().is_some_and(|usage| match operation {
                PluginHostOperation::ExportTelemetry
                | PluginHostOperation::ExportOtlp
                | PluginHostOperation::RenewCredential
                | PluginHostOperation::TranslateBlocks => false,
                PluginHostOperation::CollectUsage => !usage.collector_argv.is_empty(),
                PluginHostOperation::ResetUsage => !usage.reset_argv.is_empty(),
                PluginHostOperation::DecorateActivity => {
                    usage.activity && !usage.collector_argv.is_empty()
                }
            })
        })
        .collect::<Vec<_>>();
    if hosts.is_empty() {
        return PluginCommandRoute::Unavailable(
            "Released Plugin host does not support this usage operation".to_owned(),
        );
    }
    let installed = connected_plugin_inventory();
    let mut candidates = hosts
        .into_iter()
        .flat_map(|host| {
            installed
                .iter()
                .filter(move |installed| {
                    installed.plugin.state == PluginInstallationState::Active
                        && host.id == installed.plugin.plugin_id
                        && host.plugin_version.as_deref()
                            == Some(installed.plugin.plugin_version.as_str())
                        && host.artifact_digest.as_deref()
                            == Some(installed.plugin.generation_digest.as_str())
                })
                .map(move |installed| {
                    (
                        host.plugin_version.as_deref().unwrap_or_default(),
                        installed.machine_id.clone(),
                        installed.plugin.clone(),
                    )
                })
        })
        .collect::<Vec<_>>();
    candidates.retain(|candidate| allows_vendor_request(&candidate.2.plugin_id, &candidate.1));
    if let Some(machine) = preferred_machine.as_deref() {
        candidates.retain(|candidate| candidate.1 == machine);
    }
    candidates.sort_by(|left, right| {
        semver::Version::parse(right.0)
            .ok()
            .cmp(&semver::Version::parse(left.0).ok())
            .then(left.1.cmp(&right.1))
            .then(left.2.generation_digest.cmp(&right.2.generation_digest))
    });
    candidates.into_iter().next().map_or_else(
        || {
            PluginCommandRoute::Unavailable(preferred_machine.map_or_else(
                || "Plugin host is temporarily unavailable: no connected Machine has a matching exact generation".to_owned(),
                |machine| format!("Configured usage Machine {machine} is temporarily unavailable or has no matching active Plugin generation"),
            ))
        },
        |(_, machine_id, plugin)| PluginCommandRoute::Machine { machine_id, plugin },
    )
}

/// The same answers, from the same reads in the same order. No answer is a
/// Machine that the policy refuses or that the owner did not choose.
#[test]
fn the_route_decides_and_reads_as_the_service_did() {
    let mut rng = Rng(12);
    for _ in 0..200_000 {
        let hosts: Vec<_> = (0..rng.below(4)).map(|_| host(&mut rng)).collect();
        let connected: Vec<_> = (0..rng.below(6))
            .filter(|_| !hosts.is_empty())
            .map(|_| ConnectedPluginInventory {
                machine_id: rng.of(&MACHINES).into(),
                plugin: installed(&mut rng, &hosts),
            })
            .collect();
        let preferred = (rng.below(3) == 0).then(|| rng.of(&MACHINES).to_owned());
        let operation = rng.of(&OPERATIONS);
        let (local, refused) = (rng.below(2) > 0, rng.below(4_096));
        let admitted = |plugin: &str, machine: &str| {
            let plugin = PLUGINS.iter().position(|id| *id == plugin).unwrap();
            let machine = MACHINES.iter().position(|id| *id == machine).unwrap();
            refused >> (plugin * 4 + machine) & 1 == 0
        };
        let decide = |old: bool| {
            let reads = RefCell::new(Vec::new());
            let read = |what: String| reads.borrow_mut().push(what);
            let bootstrap = || {
                read("bootstrap".into());
                local
            };
            let installed = || {
                read("inventory".into());
                connected.clone()
            };
            let admits = |plugin: &str, machine: &str| {
                read(format!("{plugin} {machine}"));
                admitted(plugin, machine)
            };
            let route = if old {
                old_route(
                    &hosts,
                    preferred.clone(),
                    operation,
                    bootstrap,
                    installed,
                    admits,
                )
            } else {
                route(
                    &hosts,
                    preferred.as_deref(),
                    operation,
                    bootstrap,
                    installed,
                    admits,
                )
            };
            if let PluginCommandRoute::Machine { machine_id, plugin } = &route {
                assert!(admitted(&plugin.plugin_id, machine_id));
                assert!(
                    preferred
                        .as_ref()
                        .is_none_or(|machine| machine == machine_id)
                );
            }
            (shown(&route), reads.into_inner())
        };
        assert_eq!(decide(false), decide(true));
    }
}
