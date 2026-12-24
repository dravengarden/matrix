//! Which native login serves an account's usage, recorded before the decision
//! was taken out of the target, together with how many statements each answer
//! costs. A changed digest is a changed answer or another number of reads.
use super::*;
use crate::machine_protocol::account_admission::{Capabilities, SerializedAccount};
use crate::machine_protocol::{
    MACHINE_PROTOCOL_VERSION, MachineCommand, NATIVE_RESET_PROTOCOL_VERSION,
    NATIVE_USAGE_PROTOCOL_VERSION, PluginInventory,
};
use crate::plugin_host::PluginHostSpec;
use crate::plugin_runtime::{ActivatedHostPlugin, PluginRuntime};
use crate::provider_account::{NativeIdentity, NativeProfileReceipt};
use crate::server::provider_accounts::browser::navigate_tests::{
    add_account, network_tests, pinned_supervisor, restricted_state_on,
};
use crate::store::Store;
use crate::store::provider_accounts::logins::{DispatchScope, Request};
use crate::store::provider_accounts::{Change, Mutation};
use sha2::Sha256;
use std::sync::atomic::Ordering;
use tokio::sync::mpsc::UnboundedReceiver;

mod collected;

/// The answers, and the answers with their reads.
const ANSWERS: &str = "c6c9ce9638ff4b939f8cf146316cea221037688d58e2e9a0c21a8c687236b626";
const WITH_READS: &str = "3d2c7b2a5561b902840a65bbaeec599e2ba6491be46398987ed9f497a8ae9b38";
const OWNER: &str = "owner";
const PROVIDER: &str = "claude-code";
const MACHINES: [&str; 4] = ["falcon", "hawk", "ovh", "sparrow"];

pub(in super::super) struct Rng(pub(in super::super) u64);

impl Rng {
    pub(in super::super) fn below(&mut self, bound: u64) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) % bound
    }

    fn of<T: Clone>(&mut self, items: &[T]) -> T {
        items[usize::try_from(self.below(items.len() as u64)).unwrap()].clone()
    }
}

/// Three releases: one serves usage and resets, one usage only, one neither.
fn releases(state: &AccountsState) -> Vec<(PluginInventory, String)> {
    let spec = PluginHostSpec::from_json(include_bytes!(concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../../plugins/claude-code/host.json"
    )))
    .unwrap();
    let mut hosts = Vec::new();
    let mut releases = Vec::new();
    for (index, version) in ["9.0.0", "9.0.1", "9.0.2"].into_iter().enumerate() {
        let mut source = network_tests::claude_source();
        source["version"] = version.into();
        if index == 2 {
            source["host"]
                .as_object_mut()
                .unwrap()
                .remove("account_usage");
        }
        let package = network_tests::package(source);
        let contract = package
            .manifest
            .compatibility
            .auth_contract_fingerprint
            .clone();
        let fingerprint = package.contract_fingerprint.clone();
        let (version, digest) = state.provider_catalog.install_fixture_package(package);
        let mut usage = spec.usage.clone();
        if index == 1 {
            usage.as_mut().unwrap().reset_argv.clear();
        }
        hosts.push(ActivatedHostPlugin {
            id: PROVIDER.into(),
            plugin_version: Some(version.clone()),
            artifact_digest: Some(digest.clone()),
            generation: "fixture".into(),
            slots: Vec::new(),
            ui: None,
            usage,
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
        });
        let plugin = json!({
            "plugin_id": PROVIDER, "plugin_version": version, "plugin_kind": "agent_provider",
            "generation_digest": digest, "contract_fingerprint": fingerprint, "state": "active",
        });
        releases.push((serde_json::from_value(plugin).unwrap(), contract));
    }
    Arc::make_mut(&mut state.plugin_catalog.state.write()).runtime =
        Some(Arc::new(PluginRuntime::from_default_hosts(hosts)));
    releases
}

struct World {
    state: Arc<AccountsState>,
    store: Store,
    root: tempfile::TempDir,
    account: ProviderAccountId,
    releases: Vec<(PluginInventory, String)>,
    commands: Vec<UnboundedReceiver<MachineCommand>>,
    logins: u32,
}

impl World {
    async fn new(url: &str) -> Self {
        let root = tempfile::tempdir().unwrap();
        let (state, store) = restricted_state_on(url, root.path(), &[]).await;
        store
            .execute_for_test(
                "INSERT INTO users(id, username, password_algo, password_hash) \
                 VALUES ('owner', 'owner', 'fixture', 'unused')",
            )
            .await
            .unwrap();
        let releases = releases(&state);
        let account = add_account(&store, "account", PROVIDER, "Usage").await;
        let world = Self {
            state,
            store,
            root,
            account,
            releases,
            commands: Vec::new(),
            logins: 0,
        };
        for machine in MACHINES {
            let token = world
                .store
                .create_machine_enrollment(machine, machine, 60)
                .await
                .unwrap();
            world
                .store
                .consume_machine_enrollment(
                    &token,
                    &Self::key(machine, "sign"),
                    &Self::key(machine, "seal"),
                )
                .await
                .unwrap();
            world.report(machine, 0, "active").await;
        }
        world
    }

    /// Made up; nothing signs or seals with it.
    fn key(machine: &str, role: &str) -> String {
        let bytes = Sha256::digest(format!("{machine} {role}"));
        let key = base64::engine::general_purpose::STANDARD.encode(bytes);
        if role == "sign" {
            format!("ssh-ed25519 {key}")
        } else {
            key
        }
    }

    async fn report(&self, machine: &str, release: usize, plugin_state: &str) {
        let mut plugin = serde_json::to_value(&self.releases[release].0).unwrap();
        plugin["state"] = plugin_state.into();
        // A revoked Machine cannot report.
        let _ = self
            .store
            .machine_connected(
                machine,
                &Self::key(machine, "sign"),
                "epoch",
                "linux",
                "x86_64",
                "outbound_wss",
                &json!({"plugins": [plugin]}),
            )
            .await;
    }

    /// With `unproven` the account needs serialized admission and the Machine
    /// does not report it.
    fn connect(&mut self, machine: &str, protocol: u16, unproven: bool) {
        let capabilities = if unproven {
            Capabilities::new(vec![self.serialized()], vec![])
        } else {
            Capabilities::default()
        };
        self.connect_with(machine, protocol, capabilities);
    }

    fn serialized(&self) -> SerializedAccount {
        SerializedAccount::new(PROVIDER, &self.account)
    }

    fn connect_with(&mut self, machine: &str, protocol: u16, capabilities: Capabilities) {
        let (sender, commands) = tokio::sync::mpsc::unbounded_channel();
        let _ = self.state.machine_control.install_with_account_admission(
            machine.into(),
            "epoch".into(),
            false,
            protocol,
            sender,
            capabilities,
        );
        self.commands.push(commands);
    }

    /// The host's policy is fixed for a process: another one is a restart.
    fn pin(&mut self, machines: &[&str]) {
        let pins: Vec<_> = machines
            .iter()
            .map(|machine| format!("{PROVIDER}={machine}"))
            .collect();
        let state = Arc::get_mut(&mut self.state).expect("only the test holds the state");
        state.supervisor =
            pinned_supervisor(self.root.path(), &state.hub, &state.runtime_router, &pins);
    }

    /// A sign-in that stops after `steps` of its four steps. Says how far it got.
    async fn sign_in(&mut self, machine: &str, release: usize, steps: u64) -> Option<()> {
        self.logins += 1;
        let operation = format!("login-{}", self.logins);
        let (plugin, contract) = self.releases[release].clone();
        let request = Request {
            account_id: self.account.clone(),
            machine_id: machine.into(),
            method: "claude-subscription".into(),
            provider_version: plugin.plugin_version,
            generation_digest: plugin.generation_digest,
        };
        let store = &self.store;
        let claim = store
            .claim_native_provider_login(OWNER, &operation, &request)
            .await
            .ok()?;
        let revision = store.provider_accounts(OWNER).await.unwrap().revision;
        let scope = DispatchScope {
            registry_revision: revision,
            recipient_fingerprint: crate::admin::hex_sha256(Self::key(machine, "seal").as_bytes()),
        };
        if steps == 0 {
            return None;
        }
        store
            .with_provider_login_dispatch(OWNER, &operation, &claim, &scope, || Ok(()))
            .await
            .ok()?;
        let completion = NativeCompletion {
            machine_id: request.machine_id,
            recipient_fingerprint: scope.recipient_fingerprint,
            profile: NativeProfileReceipt {
                account_id: request.account_id,
                provider_id: PROVIDER.into(),
                request_id: claim.receipt.request_id,
                generation: claim.receipt.native_generation?,
                method: request.method,
                provider_version: request.provider_version,
                generation_digest: request.generation_digest,
                auth_contract_fingerprint: contract,
                identity: NativeIdentity {
                    authority: "claude-ai".into(),
                    subject: "fixture".into(),
                    tenant: Some("fixture".into()),
                },
            },
        };
        if steps == 1 {
            return None;
        }
        store
            .record_native_login_completion(OWNER, &operation, &completion)
            .await
            .ok()?;
        if steps == 2 {
            return None;
        }
        store
            .bind_native_login_identity(OWNER, &operation, &completion, revision)
            .await
            .ok()?;
        Some(())
    }

    async fn enable(&mut self, enabled: bool) {
        self.logins += 1;
        let mutation = Mutation {
            expected_revision: self.store.provider_accounts(OWNER).await.unwrap().revision,
            change: Change::SetEnabled {
                id: self.account.clone(),
                enabled,
            },
        };
        self.store
            .mutate_provider_accounts(OWNER, &format!("enable-{}", self.logins), &mutation)
            .await
            .unwrap();
    }

    /// The answers for both purposes alone and for a read, each with the
    /// number of statements it took.
    async fn answers(&mut self) -> Vec<(String, usize)> {
        let mut answers = Vec::new();
        for purpose in [Some(Purpose::Usage), Some(Purpose::Reset), None] {
            let before = crate::store::STATEMENTS.load(Ordering::Relaxed);
            let mut snapshot = UsageReadSnapshot::default();
            let target = match purpose {
                Some(purpose) => {
                    target_for(&self.state, OWNER, &self.account, purpose, &mut snapshot).await
                }
                None => target_with(&self.state, OWNER, &self.account, &mut snapshot).await,
            };
            let statements = crate::store::STATEMENTS.load(Ordering::Relaxed) - before;
            let answer = match target {
                Ok(Resolved::Native(target)) => format!(
                    "{} {} {} {}",
                    target.completion.machine_id,
                    target.operation,
                    target.provider,
                    target.installed.plugin_version
                ),
                Ok(Resolved::Portable(_)) => "portable".into(),
                Err(code) => code.into(),
            };
            answers.push((answer, statements));
        }
        for commands in &mut self.commands {
            assert!(commands.try_recv().is_err(), "a choice asks no Machine");
        }
        answers
    }
}

async fn record(url: &str) {
    let mut rng = Rng(31);
    let mut world = World::new(url).await;
    world.pin(&["ovh"]);
    let (mut answers, mut with_reads) = (Sha256::new(), Sha256::new());
    let mut revoked = std::collections::HashSet::new();
    let mut seen = std::collections::BTreeMap::<String, u32>::new();
    let mut enabled = true;
    for step in 0..1_200 {
        let machine = rng.of(&MACHINES);
        match rng.below(20) {
            0..=5 => {
                let steps = rng.of(&[0, 1, 2, 3, 3, 3, 3]);
                let release = usize::try_from(rng.of(&[0_u64, 0, 0, 1, 2])).unwrap();
                world.sign_in(machine, release, steps).await;
            }
            6..=9 => {
                let protocol = rng.of(&[
                    1,
                    NATIVE_USAGE_PROTOCOL_VERSION,
                    NATIVE_RESET_PROTOCOL_VERSION,
                    MACHINE_PROTOCOL_VERSION,
                    MACHINE_PROTOCOL_VERSION,
                ]);
                world.connect(machine, protocol, rng.below(4) == 0);
            }
            10..=11 => world.state.machine_control.disconnect(machine),
            12..=14 => {
                let release = usize::try_from(rng.of(&[0_u64, 0, 0, 1, 2])).unwrap();
                let plugin = rng.of(&["active", "active", "active", "installing"]);
                world.report(machine, release, plugin).await;
            }
            15..=17 => {
                let pins: Vec<_> = MACHINES
                    .into_iter()
                    .filter(|_| rng.below(2) == 0)
                    .take(1)
                    .collect();
                world.pin(&pins);
            }
            18 => {
                enabled = !enabled || rng.below(3) > 0;
                world.enable(enabled).await;
            }
            // Late, or no Machine would be left for the rest.
            _ if step > 1_000 && rng.below(4) == 0 && revoked.insert(machine) => {
                world.store.revoke_machine(machine).await.unwrap();
            }
            _ => {}
        }
        for (answer, statements) in world.answers().await {
            let kind = answer.split(' ').next().unwrap().to_owned();
            *seen.entry(kind).or_default() += 1;
            answers.update(format!("{answer}\n"));
            with_reads.update(format!("{answer} after {statements}\n"));
        }
    }
    eprintln!("{seen:?}");
    for expected in [
        "hawk",
        "ovh",
        "account_reset_unsupported",
        "native_login_pending",
    ] {
        assert!(seen.contains_key(expected), "{expected} in {seen:?}");
    }
    let digests = [answers, with_reads].map(|digest| format!("{:x}", digest.finalize()));
    assert_eq!(digests, [ANSWERS, WITH_READS]);
}

#[tokio::test]
async fn a_native_login_is_chosen_with_the_recorded_reads() {
    record("sqlite::memory:").await;
}

#[tokio::test]
#[ignore = "requires the owned isolated PostgreSQL fixture"]
async fn postgres_a_native_login_is_chosen_with_the_recorded_reads() {
    let url = std::env::var("MATRIX_TEST_POSTGRES_URL").expect("isolated PostgreSQL fixture");
    record(&url).await;
}
