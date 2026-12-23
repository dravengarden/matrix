//! Where usage operations run, recorded before the decision was taken out of
//! the service. A changed digest is a changed answer.
use super::super::{PluginCommandRoute, UsageService};
use crate::machine_control::MachineControl;
use crate::machine_protocol::{
    MACHINE_PROTOCOL_VERSION, MachineEvent, PluginHostOperation, PluginInventory,
};
use crate::plugin_runtime::{ActivatedHostPlugin, PluginRuntime};
use crate::project_placement::RuntimeRestrictions;
use sha2::{Digest as _, Sha256};
use std::sync::Arc;

#[path = "execution_route_old_rule.rs"]
mod old_rule;

const RECORDED: &str = "41f21a35dbfd2c44a021df4c3b82dc748f817bf93813575a968102026aebc0a7";
const MACHINES: [&str; 4] = ["falcon", "hawk", "local", "ovh"];
const PLUGINS: [&str; 3] = ["antigravity", "claude-code", "codex"];
const VERSIONS: [&str; 4] = ["1.9.0", "1.10.0", "2.0.0", "not-a-version"];
const OPERATIONS: [PluginHostOperation; 5] = [
    PluginHostOperation::CollectUsage,
    PluginHostOperation::CollectUsage,
    PluginHostOperation::ResetUsage,
    PluginHostOperation::DecorateActivity,
    PluginHostOperation::RenewCredential,
];

struct Rng(u64);

impl Rng {
    fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % bound
    }

    fn of<T: Copy>(&mut self, items: &[T]) -> T {
        items[usize::try_from(self.below(items.len() as u64)).unwrap()]
    }
}

fn host(rng: &mut Rng) -> ActivatedHostPlugin {
    let mut usage = super::super::tests::openai_usage_binding();
    usage.account = rng.of(&["account", "account", "account", "other"]).into();
    let argv = |some: bool| {
        if some {
            vec!["fixture".to_owned()]
        } else {
            Vec::new()
        }
    };
    usage.collector_argv = argv(rng.below(4) > 0);
    usage.reset_argv = argv(rng.below(2) > 0);
    usage.activity = rng.below(2) > 0;
    let released = rng.below(6) > 0;
    let version = rng.of(&VERSIONS);
    ActivatedHostPlugin {
        id: rng.of(&PLUGINS).into(),
        plugin_version: released.then(|| version.into()),
        artifact_digest: released.then(|| format!("sha256:{version}{}", rng.below(2))),
        generation: "fixture".into(),
        slots: Vec::new(),
        ui: None,
        usage: (rng.below(8) > 0).then_some(usage),
        label: None,
        adapter_slot: None,
        login_fields: None,
        rpc_argv: Vec::new(),
        visual: None,
        native_capabilities: Vec::new(),
        refresh_free_collector: false,
        refresh_free_reset: false,
        idle_renewal: false,
        refresh_free_translation: false,
    }
}

/// Mostly a release that a host has, sometimes in another state or generation.
fn installed(rng: &mut Rng, hosts: &[ActivatedHostPlugin]) -> PluginInventory {
    let host = &hosts[usize::try_from(rng.below(hosts.len() as u64)).unwrap()];
    let version = host.plugin_version.as_deref().unwrap_or("1.9.0");
    let digest = host.artifact_digest.as_deref().unwrap_or("sha256:none");
    serde_json::from_value(serde_json::json!({
        "plugin_id": if rng.below(8) > 0 { &host.id } else { "codex" },
        "plugin_version": version,
        "generation_digest": if rng.below(8) > 0 { digest } else { "sha256:else" },
        "contract_fingerprint": "fixture",
        "state": rng.of(&["active", "active", "active", "active", "installing", "failed"]),
    }))
    .unwrap()
}

fn restrictions(rng: &mut Rng) -> RuntimeRestrictions {
    let mut pins = Vec::new();
    for plugin in PLUGINS {
        for machine in MACHINES {
            if rng.below(3) == 0 {
                pins.push(format!("{plugin}={machine}"));
            }
        }
    }
    // Claude may be pinned to one Machine only.
    let mut claude = false;
    pins.retain(|pin| !pin.starts_with("claude-code") || !std::mem::replace(&mut claude, true));
    RuntimeRestrictions::parse(&pins).unwrap()
}

fn shown(route: &PluginCommandRoute) -> String {
    match route {
        PluginCommandRoute::Bootstrap => "bootstrap".into(),
        PluginCommandRoute::Unavailable(detail) => detail.clone(),
        PluginCommandRoute::Machine { machine_id, plugin } => {
            format!(
                "{machine_id} {} {} {}",
                plugin.plugin_id, plugin.plugin_version, plugin.generation_digest
            )
        }
    }
}

#[tokio::test]
async fn the_service_chooses_as_recorded_and_asks_no_machine() {
    let mut rng = Rng(11);
    let mut digest = Sha256::new();
    let mut seen = [0_u32; 6];
    for _ in 0..4_000 {
        let root = tempfile::tempdir().unwrap();
        let catalog =
            Arc::new(crate::plugin_catalog::PluginCatalog::open(root.path(), None).unwrap());
        let hosts: Vec<_> = (0..=rng.below(4)).map(|_| host(&mut rng)).collect();
        if rng.below(20) > 0 {
            Arc::make_mut(&mut catalog.state.write()).runtime =
                Some(Arc::new(PluginRuntime::from_default_hosts(hosts.clone())));
        }
        let control = Arc::new(MachineControl::default());
        let mut commands = Vec::new();
        for machine in MACHINES {
            if rng.below(4) == 0 {
                continue;
            }
            let (sender, receiver) = tokio::sync::mpsc::unbounded_channel();
            let connection = control.install(
                machine.into(),
                "epoch".into(),
                false,
                MACHINE_PROTOCOL_VERSION,
                sender,
            );
            let plugins = (0..rng.below(4))
                .map(|_| installed(&mut rng, &hosts))
                .collect();
            control.record_remote(
                &connection,
                MachineEvent::PluginInventory {
                    plugins,
                    observed_at_ms: 1,
                },
            );
            commands.push(receiver);
        }
        let service = UsageService::with_plugin_catalog(None, None, catalog, control)
            .with_runtime_restrictions(Arc::new(restrictions(&mut rng)));
        if rng.below(3) == 0 {
            service
                .execution_machines
                .write()
                .insert("account".into(), rng.of(&MACHINES).into());
        }
        for account in ["account", "other"] {
            let route = service.command_route(account, rng.of(&OPERATIONS));
            let answer = shown(&route);
            seen[match &route {
                PluginCommandRoute::Bootstrap => 0,
                PluginCommandRoute::Machine { .. } => 1,
                PluginCommandRoute::Unavailable(detail) => match detail.as_bytes()[0] {
                    b'U' => 2,
                    b'R' => 3,
                    b'C' => 4,
                    _ => 5,
                },
            }] += 1;
            digest.update(answer);
            digest.update(b"\n");
        }
        for commands in &mut commands {
            assert!(commands.try_recv().is_err(), "a choice asks no Machine");
        }
    }
    assert!(seen.iter().all(|count| *count > 50), "{seen:?}");
    assert_eq!(format!("{:x}", digest.finalize()), RECORDED);
}
